use std::time::Duration;

use quick_xml::Reader;
use quick_xml::events::Event;
use reqwest::StatusCode;
use reqwest::header::CONTENT_TYPE;
use url::Url;

const PROPFIND_BODY: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:">
  <d:prop>
    <d:displayname/>
    <d:resourcetype/>
    <d:getcontenttype/>
    <d:getcontentlength/>
  </d:prop>
</d:propfind>"#;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebDavEntry {
	pub name: String,
	pub url: String,
	pub is_dir: bool,
	pub content_type: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct DavProps {
	displayname: Option<String>,
	collection: bool,
	content_type: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct DavResponse {
	href: Option<String>,
	props: DavProps,
}

pub fn normalize_remote_url(input: &str) -> Result<String, String> {
	let trimmed = input.trim();
	if trimmed.is_empty() {
		return Err("Enter the WebDAV address.".to_string());
	}
	let candidate = if trimmed.contains("://") { trimmed.to_string() } else { format!("https://{trimmed}") };
	let mut url = (
		Url::parse(&candidate)
		. map_err(|_| "That address is not a valid URL.".to_string())?
	);
	if !matches!(url.scheme(), "http" | "https") {
		return Err("WebDAV addresses must use http:// or https://.".to_string());
	}
	if url.host_str().is_none() {
		return Err("The address needs a host name.".to_string());
	}
	if !url.path().ends_with('/') {
		let mut segments = url.path_segments_mut().map_err(
			|_| "That address cannot be used as a WebDAV base URL.".to_string(),
		)?;
		segments.push("");
	}
	Ok(url.to_string())
}

/// Normalizes an optional folder inside a WebDAV server. Accepts `/` or `\`
/// separators, drops empty segments and surrounding slashes, and rejects `.`
/// or `..` segments. An empty result means the server URL is the root.
pub fn normalize_remote_folder(input: &str) -> Result<String, String> {
	let trimmed = input.trim();
	if trimmed.is_empty() {
		return Ok(String::new());
	}
	let mut parts = Vec::new();
	let normalized = trimmed.replace('\\', "/");
	for raw in normalized.split('/') {
		let part = raw.trim();
		if part.is_empty() {
			continue;
		}
		if part == "." || part == ".." {
			return Err("Folder paths cannot contain “.” or “..” segments.".to_string());
		}
		if part.chars().any(|character| character.is_control()) {
			return Err("The folder path contains invalid control characters.".to_string());
		}
		parts.push(part);
	}
	Ok(parts.join("/"))
}

/// Builds the effective WebDAV source root from a server URL and an optional
/// folder inside it. The result always ends with `/`.
pub fn resolve_remote_root(url: &str, folder: &str) -> Result<String, String> {
	let normalized_url = normalize_remote_url(url)?;
	let normalized_folder = normalize_remote_folder(folder)?;
	if normalized_folder.is_empty() {
		return Ok(normalized_url);
	}
	let mut parsed = (
		Url::parse(&normalized_url)
		. map_err(|_| "That address is not a valid URL.".to_string())?
	);
	{
		let mut segments = (
			parsed
			. path_segments_mut()
			. map_err(|_| "That WebDAV address cannot contain a folder.".to_string())?
		);
		segments.pop_if_empty();
		for part in normalized_folder.split('/') {
			segments.push(part);
		}
		segments.push("");
	}
	Ok(parsed.to_string())
}

fn async_client() -> Result<reqwest::Client, String> {
	static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
	if let Some(client) = CLIENT.get() {
		return Ok(client.clone());
	}
	let client = (
		reqwest::Client::builder()
		. connect_timeout(Duration::from_secs(15))
		. timeout(Duration::from_secs(30))
		. user_agent(format!("Legato/{}", crate::model::APP_VERSION))
		. build()
		. map_err(|error| format!("could not create HTTP client: {error}"))?
	);
	let _ = CLIENT.set(client.clone());
	Ok(client)
}

fn status_error(status: StatusCode) -> String {
	match status {
		StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => format!("The server rejected the username or app password (HTTP {}).", status.as_u16()),
		StatusCode::NOT_FOUND => "The WebDAV address was not found (HTTP 404). Check the URL, including the folder path.".to_string(),
		StatusCode::METHOD_NOT_ALLOWED => "This address does not accept WebDAV requests (HTTP 405). Check the URL.".to_string(),
		_ => format!("The server returned HTTP {}.", status.as_u16()),
	}
}

async fn propfind(
	url: &str,
	username: &str,
	password: &str,
	depth: &str,
) -> Result<String, String> {
	let client = async_client()?;
	let method = reqwest::Method::from_bytes(b"PROPFIND").map_err(|error| error.to_string())?;
	let mut request = (
		client
		. request(method, url)
		. header("depth", depth)
		. header(CONTENT_TYPE, "application/xml; charset=utf-8")
		. body(PROPFIND_BODY)
	);
	if !username.is_empty() {
		request = request.basic_auth(username, Some(password));
	}
	let response = request.send().await.map_err(|error| {
		if error.is_connect() {
			format!("Could not connect to the server: {error}")
		} else if error.is_timeout() {
			"Timed out while contacting the server.".to_string()
		} else {
			format!("Could not contact the server: {error}")
		}
	})?;
	let status = response.status();
	if status == StatusCode::MULTI_STATUS || status.is_success() {
		return response.text().await.map_err(
			|error| format!("Could not read the server response: {error}"),
		);
	}
	Err(status_error(status))
}

pub async fn test_connection(
	url: &str,
	folder: &str,
	username: &str,
	password: &str,
) -> Result<(), String> {
	let root_url = resolve_remote_root(url, folder)?;
	let xml = propfind(&root_url, username, password, "0").await.map_err(|error| {
		if error.contains("HTTP 404") {
			"The WebDAV URL or folder was not found (HTTP 404). Check the URL and folder path.".to_string()
		} else {
			error
		}
	})?;
	let responses = (
		parse_multistatus(&xml)
		. map_err(|error| format!("The server sent an invalid WebDAV response: {error}"))?
	);
	if responses.iter().any(|response| response.props.collection) {
		Ok(())
	} else {
		Err("The folder path does not point to a folder on the server.".to_string())
	}
}

pub async fn list_remote(
	url: &str,
	username: &str,
	password: &str,
) -> Result<Vec<WebDavEntry>, String> {
	let normalized = normalize_remote_url(url)?;
	let xml = propfind(&normalized, username, password, "1").await?;
	let responses = (
		parse_multistatus(&xml)
		. map_err(|error| format!("The server sent an invalid WebDAV response: {error}"))?
	);
	let base = Url::parse(&normalized).map_err(|_| "That address is not a valid URL.".to_string())?;
	let base_path = normalized_path(&base);
	let mut entries = Vec::new();
	for response in responses {
		let Some(href) = response.href.as_deref() else {
			continue;
		};
		let Ok(resolved) = base.join(href) else {
			continue;
		};
		if normalized_path(&resolved) == base_path {
			continue;
		}
		if resolved.scheme() != base.scheme() || resolved.host_str() != base.host_str() {
			continue;
		}
		let name = (
			response
			. props
			. displayname
			. as_deref()
			. map(str::trim)
			. filter(|value| !value.is_empty())
			. map(str::to_string)
			. unwrap_or_else(|| name_from_url(&resolved))
		);
		if name.is_empty() {
			continue;
		}
		entries.push(WebDavEntry {
			name,
			url: resolved.to_string(),
			is_dir: response.props.collection,
			content_type: response.props.content_type.map(|value| value.trim().to_string()),
		});
	}
	entries.sort_by(|left, right| {
		right
		. is_dir
		. cmp(&left.is_dir)
		. then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
	});
	Ok(entries)
}

fn normalized_path(url: &Url) -> String {
	let path = url.path().trim_end_matches('/');
	if path.is_empty() { "/".to_string() } else { path.to_string() }
}

fn name_from_url(url: &Url) -> String {
	let segment = (
		url
		. path_segments()
		. and_then(|segments| segments.filter(|part| !part.is_empty()).next_back())
		. unwrap_or("")
	);
	percent_decode(segment)
}

pub(crate) fn percent_decode(value: &str) -> String {
	let bytes = value.as_bytes();
	let mut out = Vec::with_capacity(bytes.len());
	let mut index = 0;
	while index < bytes.len() {
		if bytes[index] == b'%' && index + 2 < bytes.len() {
			let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
			if let Some(byte) = hex.and_then(|value| u8::from_str_radix(value, 16).ok()) {
				out.push(byte);
				index += 3;
				continue;
			}
		}
		out.push(bytes[index]);
		index += 1;
	}
	String::from_utf8_lossy(&out).into_owned()
}

fn parse_multistatus(xml: &str) -> Result<Vec<DavResponse>, String> {
	let mut reader = Reader::from_str(xml);
	reader.config_mut().trim_text(true);
	let mut responses = Vec::new();
	let mut current: Option<DavResponse> = None;
	let mut propstat: Option<(Option<String>, DavProps)> = None;
	let mut text_field: Option<String> = None;
	let mut text_buffer = String::new();

	loop {
		match reader.read_event() {
			Err(error) => return Err(error.to_string()),
			Ok(Event::Eof) => break,
			Ok(Event::Start(element)) => {
				let local = (
					String::from_utf8_lossy(element.name().local_name().as_ref())
					. to_ascii_lowercase()
				);
				match local.as_str() {
					"response" => {
						current = Some(DavResponse::default());
						propstat = None;
					}
					"propstat" => {
						propstat = Some((None, DavProps::default()));
					}
					"href" | "displayname" | "getcontentlength" | "getcontenttype" | "status" => {
						text_field = Some(local);
						text_buffer.clear();
					}
					"collection" => {
						if let Some((_, props)) = propstat.as_mut() {
							props.collection = true;
						}
					}
					_ => {}
				}
			}
			Ok(Event::Empty(element)) => {
				let local = (
					String::from_utf8_lossy(element.name().local_name().as_ref())
					. to_ascii_lowercase()
				);
				if local == "collection" {
					if let Some((_, props)) = propstat.as_mut() {
						props.collection = true;
					}
				}
			}
			Ok(Event::Text(text)) => {
				if text_field.is_some() {
					text_buffer.push_str(&text.unescape().map_err(|error| error.to_string())?);
				}
			}
			Ok(Event::CData(data)) => {
				if text_field.is_some() {
					text_buffer.push_str(&String::from_utf8_lossy(data.as_ref()));
				}
			}
			Ok(Event::End(element)) => {
				let local = (
					String::from_utf8_lossy(element.name().local_name().as_ref())
					. to_ascii_lowercase()
				);
				match local.as_str() {
					"href" => {
						if let Some(response) = current.as_mut() {
							response.href = Some(text_buffer.trim().to_string());
						}
					}
					"displayname" => {
						if let Some((_, props)) = propstat.as_mut() {
							props.displayname = Some(text_buffer.trim().to_string());
						}
					}
					"getcontenttype" => {
						if let Some((_, props)) = propstat.as_mut() {
							props.content_type = Some(text_buffer.trim().to_string());
						}
					}
					"status" => {
						if let Some((status, _)) = propstat.as_mut() {
							*status = Some(text_buffer.trim().to_string());
						}
					}
					"propstat" => {
						if let (Some((status, props)), Some(response)) = (
							propstat.take(),
							current.as_mut(),
						) {
							let ok = (
								status
								. as_deref()
								. map(|value| value.contains(" 2"))
								. unwrap_or(true)
							);
							if ok {
								if response.props.displayname.is_none() {
									response.props.displayname = props.displayname;
								}
								if response.props.content_type.is_none() {
									response.props.content_type = props.content_type;
								}
								response.props.collection |= props.collection;
							}
						}
					}
					"response" => {
						if let Some(response) = current.take() {
							responses.push(response);
						}
					}
					_ => {}
				}
				if text_field.as_deref() == Some(local.as_str()) {
					text_field = None;
				}
			}
			_ => {}
		}
	}
	Ok(responses)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn parses_namespaced_multistatus_and_skips_failed_propstat() {
		let xml = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response>
    <d:href>/dav/Koofr/</d:href>
    <d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype><d:displayname>Koofr</d:displayname></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
  </d:response>
  <d:response>
    <d:href>/dav/Koofr/Music%20Library/</d:href>
    <d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype><d:displayname>Music Library</d:displayname></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
    <d:propstat><d:prop><d:getcontentlength/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat>
  </d:response>
  <d:response>
    <d:href>/dav/Koofr/Music%20Library/Artist%20-%20Song.flac</d:href>
    <d:propstat><d:prop><d:getcontenttype>audio/flac</d:getcontenttype><d:getcontentlength>1234</d:getcontentlength></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
  </d:response>
</d:multistatus>"#;
		let responses = parse_multistatus(xml).unwrap();
		assert_eq!(responses.len(), 3);
		assert!(responses[0].props.collection);
		assert_eq!(responses[0].href.as_deref(), Some("/dav/Koofr/"));
		assert!(responses[1].props.collection);
		assert_eq!(responses[1].props.displayname.as_deref(), Some("Music Library"));
		assert!(!responses[2].props.collection);
		assert_eq!(responses[2].props.content_type.as_deref(), Some("audio/flac"));
	}

	#[test]
	fn normalizes_remote_addresses() {
		assert_eq!(
			normalize_remote_url("app.koofr.net/dav/Koofr").unwrap(),
			"https://app.koofr.net/dav/Koofr/",
		);
		assert_eq!(
			normalize_remote_url("https://app.koofr.net/dav/Koofr/").unwrap(),
			"https://app.koofr.net/dav/Koofr/",
		);
		assert!(normalize_remote_url("ftp://example.com").is_err());
		assert!(normalize_remote_url("").is_err());
	}

	#[test]
	fn decodes_percent_encoded_names() {
		assert_eq!(percent_decode("Music%20Library"), "Music Library");
		assert_eq!(percent_decode("caf%C3%A9"), "café");
		assert_eq!(percent_decode("plain"), "plain");
	}

	#[test]
	fn normalizes_remote_folders() {
		assert_eq!(normalize_remote_folder("").unwrap(), "");
		assert_eq!(normalize_remote_folder("   ").unwrap(), "");
		assert_eq!(normalize_remote_folder("Music").unwrap(), "Music");
		assert_eq!(normalize_remote_folder(" /Music/Legato/ ").unwrap(), "Music/Legato");
		assert_eq!(normalize_remote_folder(r"\Music\Legato\ ").unwrap(), "Music/Legato");
		assert_eq!(normalize_remote_folder("Music // Legato").unwrap(), "Music/Legato");
		assert_eq!(normalize_remote_folder("My Music/café").unwrap(), "My Music/café");
		assert!(normalize_remote_folder("..").is_err());
		assert!(normalize_remote_folder("Music/../Other").is_err());
		assert!(normalize_remote_folder("./Music").is_err());
		assert!(normalize_remote_folder("Music/\u{7}bad").is_err());
	}

	#[test]
	fn resolves_remote_roots_under_the_server_url() {
		let base = "https://app.koofr.net/dav/Koofr";
		assert_eq!(resolve_remote_root(base, "").unwrap(), "https://app.koofr.net/dav/Koofr/");
		assert_eq!(
			resolve_remote_root(base, "Music").unwrap(),
			"https://app.koofr.net/dav/Koofr/Music/",
		);
		assert_eq!(
			resolve_remote_root(base, " /Music/Legato/ ").unwrap(),
			"https://app.koofr.net/dav/Koofr/Music/Legato/",
		);
		assert_eq!(
			resolve_remote_root(base, "My Music/café").unwrap(),
			"https://app.koofr.net/dav/Koofr/My%20Music/caf%C3%A9/"
		);
		assert_eq!(
			resolve_remote_root("https://example.test/My%20Music", "Jazz").unwrap(),
			"https://example.test/My%20Music/Jazz/"
		);
		assert!(resolve_remote_root("ftp://example.test/dav", "Music").is_err());
		assert!(resolve_remote_root(base, "../Music").is_err());
	}

	#[test]
	fn legacy_remote_settings_without_a_folder_still_load() {
		let config: crate::model::RemoteConfig = (
			serde_json::from_str(
				r#"{"id":"r1","name":"Old","url":"https://example.test/dav/","username":"u"}"#,
			)
			. unwrap()
		);
		assert_eq!(config.folder, "");
		assert_eq!(config.root_url().unwrap(), "https://example.test/dav/");
	}
}
