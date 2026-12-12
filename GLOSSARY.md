# Glossary

Domain terms as Stacktite uses them. Code, docs and UI copy should use these words with these meanings.

**Minor unit.** The smallest unit of a currency, the unit amounts are stored in: pence for GBP, cents for EUR, yen for JPY, fils for KWD. A `Money` holds a whole number of minor units.

**Minor-unit exponent.** How many decimal places separate a currency's major unit from its minor unit, as ISO 4217 defines it: 2 for GBP, 0 for JPY, 3 for KWD. `Currency` knows its own exponent, so callers never multiply or divide by 100.

**Canonical amount.** The single decimal rendering of a `Money` from `Money::to_decimal_string`: an optional `-`, the whole part with no grouping, then exactly the currency's number of decimal places (`-10.50`, `1050`, `1.234`). Dedupe fingerprints and every frontend use it, so they agree on the digits. Symbols and thousands separators are display decoration added on top.

**Calendar date.** A day in the Gregorian calendar with no time of day and no time zone, such as 12 December 2026. Stacktite's `Date` holds one, from 0001-01-01 to 9999-12-31. Its canonical form is ISO 8601 `YYYY-MM-DD` (`2026-12-12`): the ledger stores dates as that text, which sorts in date order. Bank formats such as `12/12/2026` are read by each importer and never stored.

**Posted date.** The day a transaction posted to the account, as the bank's statement gives it. It is a calendar date, not an instant, so it never moves when the time zone changes. Some banks also give the day a card was used; that is a different date and is not the posted date.
