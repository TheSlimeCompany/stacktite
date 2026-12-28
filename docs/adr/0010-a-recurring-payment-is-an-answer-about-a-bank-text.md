# A recurring payment is an answer about a bank text, not a set of transactions

**Status:** accepted 2026-12-28.

The ledger finds payments that repeat, and the user confirms or dismisses each one. The ledger has to remember the answer while imports add transactions, undoing an import removes them, and the price changes.

## What is stored

One row in `recurring_payments` for each answer: the account, the bank text with its digits taken out, how often the payment was found to repeat, and whether the user confirmed or dismissed it. There is at most one answer for an account and a text.

Nothing else is stored. The dates, the price and its last change, the next due date and whether the payment looks stopped are worked out from the transactions whenever they are asked for. No row points at a transaction, so none can point at one that has gone.

The digits are taken out because some banks add a changing reference, such as "STREAMLINE TV 8841". This is only for finding payments. The fingerprint ([ADR-0003](0003-content-fingerprint-for-import-dedupe.md)) doesn't change.

## What happens to an answer

- **Undoing an import** leaves it. The payment is described by the transactions that are left, and isn't listed while there are none. Importing the file again brings it back, still confirmed. The answer isn't part of what the undo takes back, so the user isn't asked about it.
- **Deleting the account** deletes it.
- **Removing a confirmed payment** turns it into a dismissal, or it would be suggested again at once.
- **A dismissal** covers the text in that account however often it later repeats. A dismissed pattern that is still there can be confirmed after all.

## Considered options

- **Link each transaction to its payment.** Every import would have to add links, undoing one would have to remove them, and a payment could be left with none.
- **Store the suggestions.** They follow from the transactions, so a stored list could only go out of date. ADR-0007 decided the same for likely pairs.
- **Forget the answer with its last transaction.** Undoing an import and importing the file again is how a user corrects a mistake, and they would have to answer again.

## Consequences

- **Accepted: an answer can outlast its transactions.** Its text stays in the file, unseen, until the account is deleted.
- **Accepted: two payments with the same text in one account aren't told apart.** On the same day they count as one payment of their total. On different days they usually aren't found.
- **Accepted: a bill whose amount changes most times isn't found**, unless it is yearly. Dates alone can't tell it from regular shopping.
- Changing how the text is made needs a migration that rewrites the stored ones. The limits on days and amounts are constants in the ledger and need none.
