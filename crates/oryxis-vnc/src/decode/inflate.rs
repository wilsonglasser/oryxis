//! One zlib stream that lives as long as the connection (Zlib, ZRLE and
//! Tight each keep theirs): every rectangle's data is a sync-flushed piece
//! of it, inflated whole, never past a cap the caller sets from the
//! rectangle's size.

use flate2::{Decompress, FlushDecompress, Status};

pub(crate) struct Inflate(Decompress);

impl Default for Inflate {
    fn default() -> Self {
        Self(Decompress::new(true))
    }
}

impl Inflate {
    /// Inflate `input` whole. More than `cap` bytes out is an error: a
    /// server's data never decodes to more than its rectangle needs.
    pub(crate) fn chunk(&mut self, input: &[u8], cap: usize) -> Result<Vec<u8>, String> {
        let mut out: Vec<u8> = Vec::with_capacity(cap.min(input.len().saturating_mul(4).max(4096)));
        let mut consumed = 0usize;
        loop {
            if out.len() == out.capacity() {
                if out.len() >= cap {
                    // Full at the cap: anything still to come is too much.
                    let mut probe = Vec::with_capacity(1);
                    let before = self.0.total_out();
                    self.0
                        .decompress_vec(&input[consumed..], &mut probe, FlushDecompress::Sync)
                        .map_err(|e| format!("zlib: {e}"))?;
                    if self.0.total_out() > before {
                        return Err(format!("the data inflates past the {cap} bytes its rectangle needs"));
                    }
                    return Ok(out);
                }
                let more = (cap - out.len()).min(out.len().max(64 * 1024));
                out.reserve_exact(more);
            }
            let (in_before, out_before) = (self.0.total_in(), self.0.total_out());
            let status = self
                .0
                .decompress_vec(&input[consumed..], &mut out, FlushDecompress::Sync)
                .map_err(|e| format!("zlib: {e}"))?;
            consumed += (self.0.total_in() - in_before) as usize;
            let produced = self.0.total_out() - out_before;
            let room_left = out.len() < out.capacity();
            if status == Status::StreamEnd || (consumed == input.len() && room_left) {
                return Ok(out);
            }
            if produced == 0 && consumed == input.len() {
                return Ok(out);
            }
            if produced == 0 && (self.0.total_in() - in_before) == 0 && room_left {
                return Err("zlib: the stream does not advance".into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compress, Compression, FlushCompress};

    /// One sync-flushed piece of a compressor that goes on.
    fn piece(compressor: &mut Compress, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len() + 1024);
        compressor.compress_vec(data, &mut out, FlushCompress::Sync).unwrap();
        out
    }

    #[test]
    fn pieces_of_one_stream_inflate_in_turn() {
        let mut compressor = Compress::new(Compression::default(), true);
        let mut inflate = Inflate::default();
        let first = vec![7u8; 100_000];
        let second: Vec<u8> = (0..50_000u32).map(|i| (i % 251) as u8).collect();
        let a = piece(&mut compressor, &first);
        let b = piece(&mut compressor, &second);
        assert_eq!(inflate.chunk(&a, first.len()).unwrap(), first);
        assert_eq!(inflate.chunk(&b, second.len()).unwrap(), second);
    }

    #[test]
    fn data_that_inflates_past_its_rectangle_is_refused() {
        let mut compressor = Compress::new(Compression::default(), true);
        let data = piece(&mut compressor, &vec![0u8; 10_000]);
        assert!(Inflate::default().chunk(&data, 1_000).is_err());
    }
}
