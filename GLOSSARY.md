# Glossary

Domain terms as Stacktite uses them. Code, docs and UI copy should use these words with these meanings.

**Minor unit.** The smallest unit of a currency, the unit amounts are stored in: pence for GBP, cents for EUR, yen for JPY, fils for KWD. A `Money` holds a whole number of minor units.

**Minor-unit exponent.** How many decimal places separate a currency's major unit from its minor unit, as ISO 4217 defines it: 2 for GBP, 0 for JPY, 3 for KWD. `Currency` knows its own exponent, so callers never multiply or divide by 100.

**Canonical amount.** The single decimal rendering of a `Money` from `Money::to_decimal_string`: an optional `-`, the whole part with no grouping, then exactly the currency's number of decimal places (`-10.50`, `1050`, `1.234`). Dedupe fingerprints and every frontend use it, so they agree on the digits. Symbols and thousands separators are display decoration added on top.
