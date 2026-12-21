use std::io::{Read, Seek};

pub trait ReadSeek: Read + Seek + Send + Sync {}

impl<T: Read + Seek + Send + Sync> ReadSeek for T {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentEntry {
	pub name: String,
	pub document_id: String,
	pub uri: String,
	pub is_dir: bool,
	pub size: u64,
	pub modified_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentInfo {
	pub name: String,
	pub document_id: String,
	pub size: u64,
	pub modified_ms: Option<u64>,
}

/// Platform folder/document access for Android Storage Access Framework trees.
pub trait DocumentProvider: Send + Sync {
	fn list_documents(
		&self,
		tree_uri: &str,
		parent_document_id: &str,
	) -> Result<Vec<DocumentEntry>, String>;

	fn root_info(&self, tree_uri: &str) -> Result<DocumentInfo, String>;

	fn fingerprint(&self, uri: &str) -> Result<String, String>;

	fn open_document(&self, uri: &str) -> Result<Box<dyn ReadSeek>, String>;

	fn release_tree(&self, _tree_uri: &str) {}
}

/// Stand-in used on desktop and in headless tests without SAF.
pub struct UnsupportedDocumentProvider;

impl DocumentProvider for UnsupportedDocumentProvider {
	fn list_documents(
		&self,
		_tree_uri: &str,
		_parent_document_id: &str,
	) -> Result<Vec<DocumentEntry>, String> {
		Err("Storage Access Framework folders are not available on this platform.".to_string())
	}

	fn root_info(&self, _tree_uri: &str) -> Result<DocumentInfo, String> {
		Err("Storage Access Framework folders are not available on this platform.".to_string())
	}

	fn fingerprint(&self, _uri: &str) -> Result<String, String> {
		Err("Storage Access Framework folders are not available on this platform.".to_string())
	}

	fn open_document(&self, _uri: &str) -> Result<Box<dyn ReadSeek>, String> {
		Err("Storage Access Framework folders are not available on this platform.".to_string())
	}
}
