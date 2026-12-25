# Undoing an import takes back what it stored, including the bank ids it saved

**Status:** accepted 2026-12-25. It answers the question [ADR-0005](0005-each-stored-transaction-answers-for-one-line.md) left open: what happens to the bank transaction ids an import saved on transactions it matched.

An import stores two things in an account: new transactions, and a bank transaction id on each transaction it matched that had none. Every transaction points at the import that added it (`import_id`), but nothing said which import saved an id. If an undo left those ids behind, a file imported into the wrong account would leave its ids on that account's transactions, and an id is never replaced, so the right file could not put them right.

Migration 8 therefore adds `bank_id_saved_by` to `transactions`: the import that saved the id on a transaction another import had added. Undoing an import then does three things in one write:

1. It takes the bank transaction id off every transaction whose id this import saved.
2. It deletes the transactions this import added, whatever has been done to them since. Their categories go with them.
3. It deletes the record of the import.

Everything else stays: transactions added by other imports, an account the import created, and anything stored before it was recorded. Transactions from before migration 4 have no `import_id` and can't be undone, and ids saved before migration 8 have no `bank_id_saved_by` and stay.

The undo takes the effect the user confirmed: how many transactions go, how many of them have a category, how many ids are taken off, and whether a later import skipped lines. If any of that has changed, it writes nothing and the user is asked again.

## A transaction belongs to the import that added it

When file B repeats a line that import A stored, B skips it. Undoing A removes that transaction, although B's file had it too. We don't record which transactions an import matched, so the ledger can't hand the transaction over to B. The confirmation says that the transactions going include any that a later import skipped, and importing B's file again brings them back.

In the same way, if B saved an id and C later matched by that id, undoing B takes the id off, although C's file had it too. The next file that gives the id saves it again.

## The column mapping stays, and the last import moves back

The account's saved column mapping is kept when the import that set it is undone. It describes how the bank lays out its files, not what one of them held, and the mapping before it was overwritten, so there is nothing to go back to. A wrong mapping is easy to put right: the import sheet always opens on the columns, before the preview.

The account's last import, and the account the import sheet starts on, are read from the newest import that is still recorded. Undoing an import into the wrong account therefore also stops the sheet from offering that account next time.

## Considered options

- **Leave saved ids in place.** No migration is needed, but a mistaken import could then never be fully undone, for the reason above.
- **Take off every id that appears in the undone import's file.** The ledger doesn't keep the file, and an id a transaction was added with is not the import's to take.
- **Record every match between an import and a transaction**, so that a transaction goes only when no import that had it is left. It would keep B's lines when A is undone. But it stores a row for every skipped line of every import, and a transaction that outlives its import would keep the payee, memo and fingerprint of the file the user said was wrong. We can add it later if undoing older imports turns out to be common.
- **Mark an import as undone instead of deleting it.** Every query would need a filter for it, which ADR-0004 already rejected.

## Consequences

- Undoing the newest import puts the account back as it was before it, and importing the same file again adds the same rows, under new ids. When an older import is undone and later files overlapped it, importing only that file again may not bring everything back; importing the later files again as well does.
- We checked this on the model of ADR-0005 (up to three identical transactions, through up to three files that cover whole days). In all 9,206 histories, after undoing any one import, importing every file again leaves what the files describe, and importing the others again leaves what those describe. `crates/ledger/src/import/histories.rs` holds the check.
- Until an overlapping file is imported again, the balance is short by the transactions that went. The confirmation is the only warning.
- Categories on removed transactions are lost. Importing the file again doesn't bring them back.
- An import that added nothing and saved no ids has nothing to take back. The app lists it and offers no undo. The ledger would accept one, and only its record would go.
- A later feature that attaches something to a transaction, such as a note or a transfer link, must decide what an undo does with it and count it in the effect the user confirms.
