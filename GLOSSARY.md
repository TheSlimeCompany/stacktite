# Glossary

Domain terms as Stacktite uses them. Code, docs and UI copy should use these words with these meanings.

**Minor unit.** The smallest unit of a currency, the unit amounts are stored in: pence for GBP, cents for EUR, yen for JPY, fils for KWD. A `Money` holds a whole number of minor units.

**Minor-unit exponent.** How many decimal places separate a currency's major unit from its minor unit, as ISO 4217 defines it: 2 for GBP, 0 for JPY, 3 for KWD. `Currency` knows its own exponent, so callers never multiply or divide by 100.

**Canonical amount.** The single decimal rendering of a `Money` from `Money::to_decimal_string`: an optional `-`, the whole part with no grouping, then exactly the currency's number of decimal places (`-10.50`, `1050`, `1.234`). Dedupe fingerprints and every frontend use it, so they agree on the digits. Symbols and thousands separators are display decoration added on top.

**Calendar date.** A day in the Gregorian calendar with no time of day and no time zone, such as 12 December 2026. Stacktite's `Date` holds one, from 0001-01-01 to 9999-12-31. Its canonical form is ISO 8601 `YYYY-MM-DD` (`2026-12-12`): the ledger stores dates as that text, which sorts in date order. Bank formats such as `12/12/2026` are read by each importer and never stored.

**Posted date.** The day a transaction posted to the account, as the bank's statement gives it. It is a calendar date, not an instant, so it never moves when the time zone changes. Some banks also give the day a card was used; that is a different date and is not the posted date.

**Statement.** What one bank file says about one account: the account details the file gives (currency, account number, sort code, each only when present) and its transactions as statement lines, in file order. A file that holds several accounts gives several statements. Every line of a statement is in one currency. `stacktite-import` builds statements and `stacktite-ledger` previews and commits them.

**Statement line.** One transaction as a statement gives it: its posted date, its amount (money out is negative), the payee, an optional memo, and the bank transaction id when the file has one. It is what the bank said, before any matching or categorising, and it carries the fingerprint the importer computed for it. When an import is committed, the ledger matches it against the account's stored transactions by bank transaction id first and then by fingerprint (ADR-0003); only a line that is not already imported becomes a transaction.

**Fingerprint.** The text that identifies a statement line by its content, such as `2026-12-12|-4.50|costa coffee|0`: the posted date, the canonical amount, the tidied payee (trimmed, whitespace collapsed, lowercased) and an occurrence index that tells identical lines in one file apart, counted in file order. A line whose fingerprint its account already holds is already imported, unless the line and the stored transaction both have a bank transaction id and the ids differ: then it is a possible duplicate. ADR-0003 defines the format and the matching rules; the format never changes without a migration.

**Order within a day.** The ledger lists transactions newest day first and, within a day, newest first. It has no time of day, so "newest" within a day means latest in the bank file's own order. An import reads the file's direction from its dates: if the first line is dated later than the last, the file is newest first; if earlier, oldest first; if both are on the same day the dates cannot tell and the file is taken to be newest first, as bank exports more often are. The ledger inserts the lines oldest first, so lines that a later import adds to a day already holding some appear above them. Fingerprints are unaffected: occurrence indices are still counted in file order.

**Bank transaction id.** The bank's own id for a transaction, such as OFX `FITID` or a transaction id column in a CSV export. Only some files have one: most CSV exports don't. Within one account, a line with the same bank transaction id as a stored transaction is already imported, whatever its fingerprint says. It is compared as exact text and never made up.

**Possible duplicate.** A statement line whose fingerprint matches a stored transaction in its account while the two have different bank transaction ids. It may be a real second transaction, such as a second coffee on the same day from a later file, or the same one under an id the bank reissued. The import preview marks it and imports it unless the user leaves it out.

**Account.** A place money is held, such as a current account, a credit card or a wallet of cash. Every transaction belongs to exactly one account. An account has a name, a kind, one currency and optionally an opening balance; it never mixes currencies. Account names are unique ignoring case, so "Everyday" and "everyday" can't both exist.

**Account kind.** What sort of account it is: current, savings, credit card or cash. There are exactly these four; the ledger refuses any other.

**Opening balance.** What an account held at the end of a given day, in the account's own currency: the account's starting point. Because it is the balance at the end of that day, it already includes every transaction on or before that day. So an account's balance is its opening balance plus only the transactions posted after that day. Transactions on or before the opening day can still be stored and listed, but they are left out of the balance. An account may have no opening balance, which is not the same as an opening balance of zero: it means no starting point was given. Its balance is then the sum of all its transactions, and it is marked as having no starting point, so a view can say the figure is only a running total.

**Transaction.** Money moving into or out of one account on one day, as the ledger stores it: its account, posted date, amount, payee, an optional memo, its fingerprint and the bank's transaction id when the file had one. Its amount is always in its account's currency; the ledger refuses any other. The ledger stores posted transactions only.

**Sign convention.** Amounts are signed from the account's point of view: money out of the account is negative and money in is positive. A £4.50 card payment is `-4.50`, and a salary paid in is positive. A credit card follows the same rule, so spending on it is negative and a repayment to it is positive, and its balance is usually negative: money owed.

**Posted.** A transaction is posted once the bank has settled it into the account and it appears on the statement with its posted date. Posted transactions don't change, which is what makes them safe to dedupe and store. Only posted transactions enter the ledger.

**Pending.** A transaction the bank has seen but not yet settled, such as a card authorisation. Its amount, payee or date may still change, or it may disappear. Stacktite never stores pending transactions: importers skip lines a file marks as pending, and the import preview says how many it skipped. The transaction arrives in a later import once it has posted.
