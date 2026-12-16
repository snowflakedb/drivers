use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use snafu::ResultExt;

use super::error::{Base64DecodeSnafu, ChunkAllocationSnafu, ChunkError};

const MIN_FALLBACK_GROWTH_BYTES: usize = 1024 * 1024;

pub(super) fn buffer_with_capacity(capacity: usize) -> Result<Vec<u8>, ChunkError> {
    let mut buffer = Vec::new();
    reserve_exact(&mut buffer, capacity)?;
    Ok(buffer)
}

pub(super) fn reserve_for_append(
    buffer: &mut Vec<u8>,
    additional: usize,
) -> Result<(), ChunkError> {
    let len = buffer.len();
    let required = len.saturating_add(additional);
    if buffer.capacity() >= required {
        return Ok(());
    }
    for target in growth_targets(buffer.capacity(), required) {
        if target > required && buffer.try_reserve_exact(target - len).is_ok() {
            return Ok(());
        }
    }
    reserve_exact(buffer, additional)
}

fn growth_targets(capacity: usize, required: usize) -> [usize; 3] {
    [
        capacity.saturating_mul(2),
        capacity.saturating_add(capacity / 4),
        required.saturating_add(MIN_FALLBACK_GROWTH_BYTES),
    ]
}

pub(super) fn decode_base64(encoded: &str) -> Result<Vec<u8>, ChunkError> {
    let mut decoded = buffer_with_capacity(encoded.len().div_ceil(4).saturating_mul(3))?;
    BASE64
        .decode_vec(encoded, &mut decoded)
        .context(Base64DecodeSnafu)?;
    Ok(decoded)
}

fn reserve_exact(buffer: &mut Vec<u8>, additional: usize) -> Result<(), ChunkError> {
    let size = (buffer.len() as u64).saturating_add(additional as u64);
    buffer
        .try_reserve_exact(additional)
        .context(ChunkAllocationSnafu { size })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffer_with_capacity_reports_an_impossible_size_instead_of_aborting() {
        let error = buffer_with_capacity(usize::MAX).unwrap_err();

        assert!(
            matches!(error, ChunkError::ChunkAllocation { size, .. } if size == usize::MAX as u64),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn buffer_with_capacity_reserves_the_requested_capacity() {
        let buffer = buffer_with_capacity(1024).unwrap();

        assert!(buffer.is_empty());
        assert!(buffer.capacity() >= 1024);
    }

    #[test]
    fn reserve_for_append_reports_an_impossible_size_and_keeps_the_contents() {
        let mut buffer = vec![1u8, 2, 3];

        let error = reserve_for_append(&mut buffer, usize::MAX).unwrap_err();

        assert!(
            matches!(error, ChunkError::ChunkAllocation { size, .. } if size == 3u64.saturating_add(usize::MAX as u64)),
            "unexpected error: {error}"
        );
        assert_eq!(buffer, [1, 2, 3]);
    }

    #[test]
    fn reserve_for_append_grows_the_buffer() {
        let mut buffer = vec![1u8, 2, 3];

        reserve_for_append(&mut buffer, 4096).unwrap();

        assert!(buffer.capacity() >= 3 + 4096);
        assert_eq!(buffer, [1, 2, 3]);
    }

    #[test]
    fn growth_targets_try_doubling_then_a_quarter_more_then_the_requirement_plus_padding() {
        assert_eq!(
            growth_targets(64 << 20, (64 << 20) + 16),
            [
                128 << 20,
                80 << 20,
                (64 << 20) + 16 + MIN_FALLBACK_GROWTH_BYTES
            ]
        );
    }

    #[test]
    fn growth_targets_saturate_instead_of_overflowing() {
        assert_eq!(
            growth_targets(usize::MAX, usize::MAX),
            [usize::MAX, usize::MAX, usize::MAX]
        );
    }

    #[test]
    fn decode_base64_round_trips_and_keeps_the_decoded_length() {
        for payload in [&b""[..], b"a", b"ab", b"abc", b"abcd", b"hello world"] {
            let encoded = BASE64.encode(payload);

            assert_eq!(decode_base64(&encoded).unwrap(), payload);
        }
    }

    #[test]
    fn decode_base64_rejects_invalid_input() {
        let error = decode_base64("not base64!").unwrap_err();

        assert!(
            matches!(error, ChunkError::Base64Decode { .. }),
            "unexpected error: {error}"
        );
    }
}
