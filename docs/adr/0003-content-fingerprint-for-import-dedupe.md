# Imported lines are deduped by a readable content fingerprint

Every statement line gets a fingerprint, computed in `stacktite-import`, and the ledger imports a line only if its account has no transaction with the same fingerprint. The fingerprint is built only from what the line says:

```
{posted}|{amount}|{payee}|{occurrence}
2026-12-12|-4.50|costa coffee|0
```

- **posted**: the posted date in its canonical form, `YYYY-MM-DD`.
- **amount**: the canonical amount from `Money::to_decimal_string`, such as `-4.50`, `1050` (JPY) or `1.200` (KWD). It never depends on how the file wrote the number.
- **payee**: the payee, trimmed, with each run of Unicode whitespace (tabs, line breaks, no-break spaces) collapsed to one space, then lowercased with Unicode's default lowercase mapping (Rust's `str::to_lowercase`). Then `\` is written as `\\` and `|` as `\|`, so every unescaped `|` is a separator.
- **occurrence**: `0` for the first line in the file with that posted date, amount and payee, `1` for the next, and so on. It tells apart identical lines, such as two coffees at the same price on the same day.

The text is stored as it is, not hashed, in its own column with a unique index on `(account, fingerprint)`. The bank's own transaction id (OFX `FITID`) is kept on the line and stored in a separate column, but is not part of the fingerprint. Neither the memo nor the currency is part of it either: fingerprints are only compared within one account, and an account has one currency.

The `Statement` type lives in `stacktite-core` and carries each line's fingerprint, so the ledger can dedupe without depending on `stacktite-import`.

We chose content over the bank's id because CSV files have no `FITID`, and some banks change their `FITID`s between exports, while users expect a CSV and an OFX export of the same account to dedupe against each other. We chose readable text over a hash because it costs no dependency, can be checked by eye when a user reports a duplicate, and can be re-derived or migrated in SQL if the format ever has to change.

## Consequences

- The format is fixed once users have imported data. Changing any part of it, including the payee tidying, needs a new ADR, a migration that rewrites stored fingerprints, and a test showing that fingerprints from earlier builds still match. `produces_the_recorded_fingerprint_text` in `crates/import/src/fingerprint.rs` holds the recorded examples; never change its expected values.
- Two genuinely different transactions with the same day, amount and payee are told apart only by their position among identical lines. If a later file holds more of them than an earlier one (for example, the earlier export ended partway through the day), the extra ones are imported as new, which is correct. If a bank drops one from a later export, the remaining ones still match the first ones imported.
- If a bank changes how it writes a payee between exports (an abbreviation, a new store number), the line no longer matches and is imported again. The preview shows this before anything is committed. The stored `FITID` leaves room to match such lines later without re-importing.
- Lowercasing is not full Unicode case folding: `STRASSE` and `Straße` do not match, and nor do text in different Unicode normalisation forms. Banks write their payees consistently, so we accept this rather than add a dependency. Unicode's case-pair stability policy keeps the lowercase mapping of existing characters unchanged between Rust releases.
