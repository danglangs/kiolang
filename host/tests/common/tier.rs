/// A heavy suite's case count (B1): `full` under `KIO_FULL=1` (CI), `quick` otherwise. The
/// suite's own variable (`KIO_GEN_N`, ..) overrides both.
pub fn tier(quick: u64, full: u64) -> u64 {
    match std::env::var("KIO_FULL") {
        Ok(v) if !v.is_empty() && v != "0" => full,
        _ => quick,
    }
}
