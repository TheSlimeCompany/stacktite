//! Turns bank export files (CSV, OFX 1.x SGML, OFX 2.x XML, QFX) into normalised
//! statements, with a dedupe fingerprint per transaction.
//!
//! This crate does no I/O beyond the bytes it is handed, and never touches the
//! database. `stacktite-ledger` decides what gets stored.
