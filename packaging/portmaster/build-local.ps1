param(
	[Parameter(ValueFromRemainingArguments = $true)]
	[string[]] $PythonArgs
)

python "$PSScriptRoot\build-local.py" @PythonArgs
exit $LASTEXITCODE
