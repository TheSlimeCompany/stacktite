# A statement is matched as a whole, and each stored transaction answers for one line

**Status:** accepted 2026-12-24. It replaces the "Matching" section of [ADR-0003](0003-content-fingerprint-for-import-dedupe.md) and the consequences there that describe it. The fingerprint format and the rule that parser output is part of it stay as they are.

ADR-0003 checks each line against the ledger on its own, so one stored transaction can answer for two lines of the same file. That gets two cases wrong, even when every file covers whole days:

- **A dropped transaction, with no warning.** The ledger holds coffee P with its bank id. A later file lists a second identical coffee with no id, then P. The first line matches P by fingerprint and the second matches P by id. Both are skipped, and the balance is one coffee short.
- **A transaction counted twice.** A file without ids holds coffee P. A file with ids then lists P and Q, and a third lists Q and P. In the third file, P has occurrence index 1, which the ledger gave to Q, so P is imported again as a possible duplicate. ADR-0003 says ids keep the ledger right when identical lines change order. Here they don't.

We therefore match the statement as a whole. Two lines have the **same content** when their posted date, amount and tidied payee are the same, which is the fingerprint without its occurrence index. Within one account, these steps run in order, each over the lines the earlier ones left. Except in step 1, a stored transaction that one line has matched is not available to another.

1. **Same bank transaction id as a stored transaction:** already imported, whatever the content. Two lines with one id are the same transaction, so both match it.
2. **The line has an id, and a stored transaction with the same content has none:** already imported. The commit saves the line's id on that transaction.
3. **The line has no id, and there is a stored transaction with the same content:** already imported.
4. **The line has an id, and there is a stored transaction with the same content, which by now can only have a different id:** a possible duplicate, imported unless the user leaves it out.
5. **Anything else:** new.

Within a step, lines are taken in file order, and each takes the matching transaction with the lowest occurrence index.

**Note, 2026-12-25 (SLI-279):** step 1 says two lines with one id are the same transaction, but the steps speak only of stored transactions, and an id can also repeat inside a file whose transaction isn't stored. The rule holds there too. The first line with an id answers for every later line of the file that has it. The first line goes through the steps, and a later one gets no match of its own: it is already imported if the first line is, and otherwise it repeats the first line and is skipped, even when the user leaves the first line out. There is one exception. If steps 1 to 3 leave the first line unmatched, a later line may still match a stored transaction without an id by its own content, as in step 2; the id is then saved on that transaction, and every line with the id is already imported. This happens after step 3, so a repeat never takes a stored transaction from another line.

The occurrence index no longer decides a match. It only keeps `(account, fingerprint)` unique: a line that is stored keeps its own index if that is free in the account, and otherwise takes the lowest free one.

## Considered options

- **Match each line on its own** (ADR-0003). We did this, and are dropping it because of the two cases above.
- **Use each stored transaction once, but don't save the id.** This fixes both cases and never changes a stored row. But a transaction first imported without an id stays anonymous, and can go on absorbing lines from later files: after a file without ids holding P, then a file with P's id, then one with only Q, Q is dropped. Saving the id prevents that.
- **Treat every match between a line with an id and a transaction without one as a possible duplicate.** Nothing would be dropped silently, but importing an export with ids over one without would mark every overlapping line.

We compared the rules on a model of up to three identical transactions, imported through up to three files, with the lines in either order and with ids on all, some or none of them. Possible duplicates were kept, which is the default.

| | Match each line alone | Use once | Use once, save the id |
| --- | --- | --- | --- |
| **Files covering whole days** (9,206 histories) | | | |
| Short with no warning | 110 | 0 | 0 |
| Short, with a possible duplicate marked | 2 | 0 | 0 |
| Counted twice | 2,034 | 0 | 0 |
| **Files that may also split a day** (31,310 histories) | | | |
| Short with no warning | 1,939 | 1,823 | 1,671 |
| Short, with a possible duplicate marked | 39 | 10 | 11 |
| Counted twice | 6,403 | 0 | 0 |

These count possible histories, not how often each one happens.

## Consequences

- **Accepted: files that split a day can still drop a line when ids are missing.** ADR-0003 accepts this for files without ids. It holds wherever a line or a stored transaction has no id: after a file without ids holding P, a file with only Q matches Q to P.
- **Accepted: some split days that came out right now come out short.** After a file without ids holding P, take a file with ids listing Q and R, then one listing R and Q. ADR-0003 imports Q again as a possible duplicate, which happens to make up for P. The new rule leaves the ledger one short. The files look exactly like the "counted twice" case above, so no rule can get both right. We choose the reading in which files cover whole days. In the model, 327 split-day histories go from right to short with no warning, and 607 go the other way.
- An import can now change a transaction it reports as already imported, by giving it an id. It changes nothing else, and never replaces an id. Undoing an import must decide what happens to the ids it saved; [ADR-0006](0006-undoing-an-import-takes-back-what-it-stored.md) does.
- If step 2 saves an id on the wrong one of several identical transactions, the count and the balance stay right, but a memo can sit beside the wrong id. When the line that does belong to that transaction arrives, it is imported and marked as a possible duplicate.
- A transaction that gains an id is matched by it from then on, so it is still recognised if the bank later changes how it writes the payee.
- No migration is needed: fingerprints already stored stay valid. A line dropped by the old rule is added when a file covering its whole day is imported again. A transaction that was counted twice stays until it is removed.
