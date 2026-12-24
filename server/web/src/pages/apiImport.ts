// The API import dialog's upload limit. The server has the same one
// (maxImportFile and importTooLarge in server/api/rust/src/routes/import_file.rs) and
// answers 413 with this text. It stops reading a much larger upload early,
// and a browser may then fail the request itself ("NetworkError when
// attempting to fetch resource" in Firefox) without reading that answer. So
// the dialog checks the size first and never sends such a file.
export const MAX_IMPORT_FILE = 10 << 20;
export const IMPORT_TOO_LARGE = "Upload a file up to 10 MB";

/** Why this file can't be imported, or "" when it can be sent. */
export function importFileError(file: { size: number }): string {
  return file.size > MAX_IMPORT_FILE ? IMPORT_TOO_LARGE : "";
}
