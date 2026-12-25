# Imported lines are matched by the bank's transaction id and a readable content fingerprint

**Status:** accepted, and replaced in part on 2026-12-24. [ADR-0005](0005-each-stored-transaction-answers-for-one-line.md) replaces the "Matching" section and the consequences that describe it. The fingerprint format and the rule that parser output is part of it still hold.

Every statement line gets a fingerprint, computed in `stacktite-import`. The fingerprint is built only from what the line says:

```
{posted}|{amount}|{payee}|{occurrence}
2026-12-12|-4.50|costa coffee|0
```

- **posted**: the posted date in its canonical form, `YYYY-MM-DD`.
- **amount**: the canonical amount from `Money::to_decimal_string`, such as `-4.50`, `1050` (JPY) or `1.200` (KWD). It never depends on how the file wrote the number.
- **payee**: the payee with invisible characters removed, trimmed, with each run of Unicode whitespace (tabs, line breaks, no-break spaces) collapsed to one space, then lowercased with Unicode's default lowercase mapping (Rust's `str::to_lowercase`). Then `\` is written as `\\` and `|` as `\|`, so every unescaped `|` is a separator.

  The invisible characters are a fixed list: control characters (Rust's `char::is_control`, Unicode category Cc) other than whitespace, the byte-order mark (U+FEFF), the zero-width space (U+200B) and the soft hyphen (U+00AD). They are removed before whitespace is collapsed, so `Costa\u{200b} Coffee` gives `costa coffee` with one space. Whitespace control characters (tab, line feed, carriage return and the rest of Rust's `char::is_whitespace`) are kept and separate words, so `Costa\tCoffee` gives `costa coffee`, not `costacoffee`. The list is fixed: it is not a Unicode category such as Cf, so it cannot change between Unicode versions and needs no dependency. Adding a character to it changes the format. Parsers still strip a leading byte-order mark while decoding; this is a second guard, for a payee that reaches the fingerprint with one anyway.
- **occurrence**: `0` for the first line in the file with that posted date, amount and payee, `1` for the next, and so on, in file order. It tells apart identical lines, such as two coffees at the same price on the same day.

The text is stored as it is, not hashed, in its own column with a unique index on `(account, fingerprint)`. Neither the memo nor the currency is part of it: fingerprints are only compared within one account, and an account has one currency. The bank's own transaction id (OFX `FITID`) is not part of the fingerprint either. It is kept on the line, stored in its own column, and compared as exact text.

The `Statement` type lives in `stacktite-core` and carries each line's fingerprint, so the ledger can match lines without depending on `stacktite-import`.

## Matching

When the ledger imports a statement into an account, it checks each line against the transactions that account already holds. The first of these rules that applies decides:

1. **Same bank transaction id as a stored transaction:** the line is already imported, whatever the fingerprint says.
2. **Same fingerprint as a stored transaction, and either of them has no bank transaction id:** the line is already imported. This is what lets a file without ids, such as most CSV exports, dedupe against one with ids.
3. **Same fingerprint as a stored transaction, both have a bank transaction id, and the ids differ:** the line is imported as new, and the preview marks it as a possible duplicate so the user can leave it out. The ledger stores it with the next free occurrence index: the lowest one for that posted date, amount and payee that no transaction in the account holds, counting the other lines the same import stores. The unique index therefore still holds.

A line that no rule matches is imported as new.

Two cases show why the bank's id comes first. Matching on the fingerprint alone gets both wrong without telling the user:

- **A day split across two files.** File A holds a £4.50 coffee from 9am. File B, a "since last download" export, holds a second £4.50 coffee from 3pm. Both lines get `2026-12-12|-4.50|costa coffee|0`. On the fingerprint alone, the second coffee is skipped and the balance is £4.50 short. With ids, the two differ, so rule 3 imports the second coffee as `2026-12-12|-4.50|costa coffee|1` and marks it as a possible duplicate.
- **Identical lines in a different order.** File A, oldest first, holds coffee X only. File B, newest first, holds coffee Y then X; the two differ only in their memos. In B, Y gets `|0` and X gets `|1`. On the fingerprint alone, Y is skipped as a match for X, and X is imported again: the ledger holds X twice and never Y. With ids, X matches its stored self by rule 1, and rule 3 imports Y and marks it as a possible duplicate.

We match on content as well as the bank's id because most CSV files have no id, and users expect a CSV and an OFX export of the same account to dedupe against each other. We match on the id first because content alone cannot tell apart identical lines that arrive in different files, and a silently short balance is the worst failure an importer can have. A flagged possible duplicate is visible; a dropped line is not. We chose readable text over a hash because it costs no dependency, can be checked by eye when a user reports a duplicate, and can be re-derived or migrated in SQL if the format ever has to change.

## Parser output is part of the format

The fingerprint is built from what a parser hands over, so each parser's output is as fixed as the format above. Which field a parser takes as the payee, and how it decodes it (the character set, entities such as `&amp;`, a leading byte-order mark), decides the fingerprint. The same holds for the text of the bank's transaction id. Every parser therefore has a recorded-fingerprint test that runs fixture bytes through the parser and checks the fingerprints and ids that come out.

## Consequences

- The format is fixed once users have imported data. Changing any part of it, including the payee tidying or what a parser gives as the payee, needs a new ADR, a migration that rewrites stored fingerprints, and a test showing that fingerprints from earlier builds still match. `produces_the_recorded_fingerprint_text` in `crates/import/src/fingerprint.rs` and each parser's recorded-fingerprint test hold the recorded examples; never change their expected values.
- The occurrence index depends on the order of identical lines in the file, not on other lines. If a later file holds more identical lines than an earlier one (for example, the earlier export ended partway through the day), the extra ones are imported as new, which is correct. If a bank drops one from a later export, the remaining ones still match the first ones imported. If two files list identical lines in different orders, ids keep the ledger right (the second case above); without ids, the count and the balance stay right, but a memo can end up on the wrong one of the identical transactions.
- **Accepted: files with no bank transaction ids that split a day can drop a line.** In the first case above, if both files are CSV, rule 2 matches the 3pm coffee to the 9am one and skips it, and the balance is £4.50 short. Nothing in the files tells the two apart. Exports that cover whole days avoid it, because each file then holds every identical line of the day.
- **Accepted: a bank that reissues its ids floods the preview.** If a bank gives the same transactions new ids in a later export, rule 1 never matches and rule 2 doesn't apply, so every overlapping line falls to rule 3 and shows as a possible duplicate for the user to leave out. This is a risk: it has been reported of some banks but not checked against a real one. We accept it, because a cluttered preview is visible and a dropped line is not.
- If a bank changes how it writes a payee between exports (an abbreviation, a new store number), the fingerprint no longer matches. A line with a bank transaction id still matches by rule 1. A line without one is imported again; the preview shows this before anything is committed.
- Lowercasing is not full Unicode case folding: `STRASSE` and `Straße` do not match, and nor does text in different Unicode normalisation forms. Banks write their payees consistently, so we accept this rather than add a dependency.
- `str::to_lowercase` follows the Unicode version of the Rust release that builds Stacktite, and a newer Unicode version can change a lowercase mapping. Unicode's case-pair stability policy keeps existing case pairs, but a character with no lowercase can gain one when its partner is newly encoded: Cherokee `Ꭰ` (U+13A0) had no lowercase until Unicode 8 and now lowercases to `ꭰ` (U+AB70). A payee holding such a character gets a new fingerprint after a toolchain upgrade, and if its line has no bank transaction id, it is imported again. We accept this risk; it can happen.
