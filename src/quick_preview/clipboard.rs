// SPDX-License-Identifier: GPL-3.0-only

//! What to put back on the clipboard after quick preview borrowed it, and the
//! wire format that hands the saved data to the `--hold-clipboard` helper.

/// Saved clipboards larger than this are not restored (the clipboard is
/// cleared instead).
pub const MAX_SAVED_BYTES: usize = 32 << 20;

/// MIME type password managers add to secrets; such a clipboard is cleared,
/// never re-served, so the manager's own timed clear keeps working.
pub const SECRET_HINT_MIME: &str = "x-kde-passwordManagerHint";

/// One clipboard type as read: `None` when it could not be read in time.
pub type Offer = (String, Option<Vec<u8>>);

/// One clipboard type to serve: (MIME type, bytes).
pub type Held = (String, Vec<u8>);

/// Why the clipboard is cleared rather than restored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClearReason {
    WasEmpty,
    Secret,
    TooLarge,
    Unreadable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestorePlan {
    /// Serve these (type, bytes) pairs as the clipboard again.
    Hold(Vec<Held>),
    Clear(ClearReason),
}

/// Decide how to restore a clipboard saved as `offers` (`None`: there was
/// no clipboard). Types that could not be read are dropped as long as one
/// type survives.
pub fn restore_plan(offers: Option<Vec<Offer>>) -> RestorePlan {
    let offers = offers.unwrap_or_default();
    if offers.is_empty() {
        return RestorePlan::Clear(ClearReason::WasEmpty);
    }
    if offers.iter().any(|(mime, _)| mime == SECRET_HINT_MIME) {
        return RestorePlan::Clear(ClearReason::Secret);
    }
    let held: Vec<Held> = offers
        .into_iter()
        .filter_map(|(mime, data)| Some((mime, data?)))
        .collect();
    if held.is_empty() {
        return RestorePlan::Clear(ClearReason::Unreadable);
    }
    if held.iter().map(|(_, d)| d.len()).sum::<usize>() > MAX_SAVED_BYTES {
        return RestorePlan::Clear(ClearReason::TooLarge);
    }
    RestorePlan::Hold(held)
}

/// Serialize saved types for the helper's stdin: a u32 count, then per
/// type a u32 length and the MIME name, a u64 length and the bytes (all
/// little-endian).
pub fn encode(types: &[Held]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(types.len() as u32).to_le_bytes());
    for (mime, data) in types {
        out.extend_from_slice(&(mime.len() as u32).to_le_bytes());
        out.extend_from_slice(mime.as_bytes());
        out.extend_from_slice(&(data.len() as u64).to_le_bytes());
        out.extend_from_slice(data);
    }
    out
}

/// Inverse of [`encode`]; None for truncated or malformed input.
pub fn decode(bytes: &[u8]) -> Option<Vec<Held>> {
    fn take<'a>(rest: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
        if rest.len() < n {
            return None;
        }
        let (head, tail) = rest.split_at(n);
        *rest = tail;
        Some(head)
    }
    let mut rest = bytes;
    let count = u32::from_le_bytes(take(&mut rest, 4)?.try_into().ok()?);
    let mut types = Vec::new();
    for _ in 0..count {
        let len = u32::from_le_bytes(take(&mut rest, 4)?.try_into().ok()?) as usize;
        let mime = String::from_utf8(take(&mut rest, len)?.to_vec()).ok()?;
        let len = usize::try_from(u64::from_le_bytes(take(&mut rest, 8)?.try_into().ok()?)).ok()?;
        types.push((mime, take(&mut rest, len)?.to_vec()));
    }
    rest.is_empty().then_some(types)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(mime: &str, data: Option<&[u8]>) -> Offer {
        (mime.to_string(), data.map(<[u8]>::to_vec))
    }

    #[test]
    fn no_clipboard_is_cleared() {
        assert_eq!(
            restore_plan(None),
            RestorePlan::Clear(ClearReason::WasEmpty)
        );
        assert_eq!(
            restore_plan(Some(vec![])),
            RestorePlan::Clear(ClearReason::WasEmpty)
        );
    }

    #[test]
    fn readable_types_are_held() {
        let plan = restore_plan(Some(vec![
            offer("text/plain", Some(b"hi")),
            offer("UTF8_STRING", Some(b"hi")),
        ]));
        assert_eq!(
            plan,
            RestorePlan::Hold(vec![
                ("text/plain".into(), b"hi".to_vec()),
                ("UTF8_STRING".into(), b"hi".to_vec()),
            ])
        );
    }

    #[test]
    fn unreadable_types_are_dropped_when_another_survives() {
        let plan = restore_plan(Some(vec![
            offer("image/png", None),
            offer("text/plain", Some(b"x")),
        ]));
        assert_eq!(
            plan,
            RestorePlan::Hold(vec![("text/plain".into(), b"x".to_vec())])
        );
    }

    #[test]
    fn all_unreadable_is_cleared() {
        assert_eq!(
            restore_plan(Some(vec![offer("image/png", None)])),
            RestorePlan::Clear(ClearReason::Unreadable)
        );
    }

    #[test]
    fn password_manager_secret_is_cleared() {
        assert_eq!(
            restore_plan(Some(vec![
                offer("text/plain", Some(b"hunter2")),
                offer(SECRET_HINT_MIME, Some(b"secret")),
            ])),
            RestorePlan::Clear(ClearReason::Secret)
        );
    }

    #[test]
    fn over_the_cap_is_cleared_at_the_cap_is_held() {
        let half = vec![0u8; MAX_SAVED_BYTES / 2];
        let at_cap = restore_plan(Some(vec![
            ("a".into(), Some(half.clone())),
            ("b".into(), Some(half.clone())),
        ]));
        assert!(matches!(at_cap, RestorePlan::Hold(_)));
        let over = restore_plan(Some(vec![
            ("a".into(), Some(half.clone())),
            ("b".into(), Some(half)),
            ("c".into(), Some(vec![1])),
        ]));
        assert_eq!(over, RestorePlan::Clear(ClearReason::TooLarge));
    }

    #[test]
    fn wire_format_round_trips() {
        let types = vec![
            ("text/plain".to_string(), b"a\0b\r\n".to_vec()),
            ("image/png".to_string(), vec![0x89, b'P', b'N', b'G']),
            ("empty".to_string(), vec![]),
        ];
        assert_eq!(decode(&encode(&types)), Some(types));
        assert_eq!(decode(&encode(&[])), Some(vec![]));
    }

    #[test]
    fn wire_format_rejects_truncation_and_trailing_bytes() {
        let bytes = encode(&[("text/plain".to_string(), b"hello".to_vec())]);
        for cut in 1..bytes.len() {
            assert_eq!(decode(&bytes[..cut]), None, "cut at {cut}");
        }
        let mut extra = bytes.clone();
        extra.push(0);
        assert_eq!(decode(&extra), None);
    }
}
