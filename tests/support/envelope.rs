//! The JSON envelope a failed command writes to stderr.

// Guest tracing lines precede the fatal JSON envelope on stderr.
pub fn envelope_bytes(stderr: &[u8]) -> &[u8] {
    let text = std::str::from_utf8(stderr).expect("utf-8 stderr");
    for marker in ["\n{\n  \"error\"", "\n{\"error\"", "{\n  \"error\""] {
        if let Some(idx) = text.rfind(marker) {
            let start = idx + usize::from(marker.starts_with('\n'));
            return &stderr[start..];
        }
    }
    let Some(start) = text.rfind('{') else {
        return stderr;
    };
    &stderr[start..]
}
