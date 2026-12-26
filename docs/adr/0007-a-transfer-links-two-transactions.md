# A transfer links two transactions and is not a category

**Status:** accepted 2026-12-26.

Paying off a credit card from a current account moves money. It doesn't spend any. The ledger holds it as two ordinary transactions, one in each account, so a report on spending would count the purchases on the card and then the payment for them.

## What a transfer is

A transfer is money moved between two of the user's own accounts. It has one or two **sides**, and each side is a transaction.

- **Two-sided:** a transaction with money out of one account, linked to one with money into another.
- **One-sided:** the other transaction isn't in Stacktite, because that account was never imported or its file hasn't been imported yet. A one-sided transfer can name the other account if Stacktite has it. It can gain its second side later.

These rules always hold:

- A transaction is a side of at most one transfer.
- The two sides are in different accounts, one with money out and one with money in. Two transactions in one account can't be a transfer, because nothing left the account. A payment that came back is a refund.
- A side has no category.
- A one-sided transfer never names its own account. A two-sided one stores no name, because its other side already says which account it is.
- A transaction with a zero amount can be marked as a one-sided transfer, but never linked to another: it has no direction, and no money moved.

## How it is stored

One migration adds two tables and a column:

```sql
CREATE TABLE transfers (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    other_account_id INTEGER REFERENCES accounts (id)
) STRICT;
CREATE INDEX transfers_other_account ON transfers (other_account_id)
    WHERE other_account_id IS NOT NULL;

ALTER TABLE transactions ADD COLUMN transfer_id INTEGER REFERENCES transfers (id)
    CHECK (transfer_id IS NULL OR category_id IS NULL);
CREATE UNIQUE INDEX transactions_transfer_account
    ON transactions (transfer_id, account_id) WHERE transfer_id IS NOT NULL;
CREATE UNIQUE INDEX transactions_transfer_direction
    ON transactions (transfer_id, amount_minor < 0) WHERE transfer_id IS NOT NULL;

CREATE TABLE dismissed_transfers (
    money_out_id INTEGER NOT NULL REFERENCES transactions (id),
    money_in_id INTEGER NOT NULL REFERENCES transactions (id),
    PRIMARY KEY (money_out_id, money_in_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX dismissed_transfers_money_in ON dismissed_transfers (money_in_id);

CREATE INDEX transactions_amount ON transactions (amount_minor, posted);
```

A side points at its transfer, as a transaction points at its category. The ids of transfers leave the ledger, so they are never reused ([ADR-0004](0004-ids-are-never-reused.md)). `dismissed_transfers` has no id of its own to hand out. It holds the pairs the user has said are not transfers. The last index is for finding likely pairs: in a trial in SQLite on 50,000 made-up transactions, most of them for the same few round amounts, that took about 25 seconds without it and a quarter of a second with it.

The other account of a side is the account of its other side, or for a one-sided transfer the account it names, if it names one. Whether a side says "to" or "from" that account comes from the sign of its amount.

| Rule | Enforced by |
| --- | --- |
| At most one transfer for each transaction | SQLite: one column |
| No category on a side | SQLite: the `CHECK` |
| Sides in different accounts | SQLite: `transactions_transfer_account` |
| At most two sides, not both money out or both money in | SQLite: `transactions_transfer_direction` |
| A zero amount is never linked | The ledger |
| A transfer has at least one side | The ledger |
| Only a one-sided transfer names an account, and never its own | The ledger |

The foreign keys have no `ON DELETE` action, so SQLite refuses to delete a transaction that a dismissed pair still holds, or an account that a transfer still names. It can't notice a transfer left with no side, or a remaining side that names no account when it should, because a side points at its transfer and not the other way round. So every write that deletes transactions needs a test that no transfer is left without a side.

## Marking, linking and taking the mark off

- **Marking** a transaction makes a one-sided transfer, with or without the other account's name. The name can be added, changed or removed later. It may be an account in another currency.
- **Linking** two transactions makes a two-sided transfer. If one of them is already one-sided, its transfer gains the second side and drops the name it held. If both are, the transfer with the lower id is kept and the other is deleted. When the user links by hand, the account of the transaction they chose replaces the account named before, even if the two differ.
- **A side of a two-sided transfer** can't be marked or linked again. The ledger refuses, and the user takes the mark off first.
- **A category** is cleared when a transaction is marked or linked. Setting a category on a side is refused in the same way, so that neither a rule nor a proposal can turn a transfer back into spending, and nobody breaks a link by changing one row. Clearing the category of a side changes nothing.
- **Taking the mark off** deletes the transfer. Both transactions stay, uncategorised. A category they had before doesn't come back.

Marking and linking return what they replaced: the categories they cleared, and the one-sided transfers they changed or merged. The ledger doesn't store it. The app has no such Undo yet, so each view that marks or links must offer one that uses this to put everything back, though a transfer that was deleted comes back under a new id.

A user can link by hand any two transactions the rules above allow. That includes two whose amounts differ, such as £100.00 out and £99.00 in after a fee, and two in different currencies. Both amounts stay exactly as the bank gave them. Stacktite stores no exchange rate and converts nothing.

## Likely pairs

The ledger looks for likely pairs whenever it is asked, and stores none of them. Two transactions are a likely pair when all of these hold:

- They are in different accounts in the same currency.
- Their amounts are exact opposites, and not zero.
- Their posted dates are at most four days apart, in either order. That covers a payment made on a Friday that posts on the Tuesday after a bank holiday.
- Neither is a side of a two-sided transfer. A one-sided transfer can gain its second side this way, but if it names an account, only from that account.
- The user hasn't dismissed this pair.

A category doesn't rule a transaction out. Someone who put payments to savings under "Other" before importing the savings account should still be told about them. The suggestion shows the category that accepting would clear.

A transaction is in one suggestion at a time. When it could be in several, the pair with the fewest days between its dates comes first, then the one whose money out was posted earliest, then the lowest ids.

Suggestions wait in Review and change nothing until the user accepts one, which links the pair as linking by hand does. If the pair has stopped being likely in the meantime, because a transaction has gone or joined another transfer, say, the accept is refused.

**A dismissed pair doesn't come back.** Dismissing records that pair only, so either transaction can still be suggested with another one, and the user can still link the two by hand. Taking the mark off a two-sided transfer dismisses its pair too, or Review would offer it again at once. The view's Undo is different: undoing an accept puts the suggestion back, and undoing a dismissal removes its record.

## When a side goes

Undoing an import and deleting an account both delete transactions. In both, the other side of a transfer stays a transfer and becomes one-sided. The money still moved between the user's own accounts, and turning that side back into spending would make the figures wrong without anyone noticing.

| What goes | What happens |
| --- | --- |
| An import that added one side of a two-sided transfer | The other side becomes one-sided and names the account the import went into |
| An import that added the only side of a transfer | The transfer goes too |
| The account of one side | The other side becomes one-sided and names no account |
| The account a one-sided transfer names | The transfer stays and names no account |

One import can't have added both sides, because it goes into one account and the sides are in two. When each side came from its own import and both imports are undone, the first undo leaves a one-sided transfer and the second removes it.

Within its one write, each does this around the deletes it already makes:

1. Delete the dismissed pairs that hold a transaction that is going.
2. On every transfer with a side that is going, set the named account: to the import's account for an undo, and to none for an account. Deleting an account also clears its name from the one-sided transfers in other accounts.
3. Delete the transactions.
4. Delete every transfer that has no side left. This and step 3 come before the import or the account itself is deleted.

As [ADR-0006](0006-undoing-an-import-takes-back-what-it-stored.md) asks, the user sees this before confirming, and the write is refused if it has changed since:

- **Undoing an import** counts the transactions going that are in a transfer, and how many of those leave a side in another account.
- **Deleting an account** counts the same two, and the one-sided transfers in other accounts that lose its name.

## What totals do

- **Spending, and what came in, went out and was left over across accounts, leave out every side.** It makes no difference whether the transfer has one side or two, or whether its currencies differ. Figures for each category leave transfers out without trying, since a side has no category.
- **"Uncategorised" means no category and not in a transfer.** A side is never waiting for a category in Review.
- **Money in and money out for one account count transfers.** They say what moved through that account, and a payment into a credit card did.
- **Balances and net worth count every side,** because the money did leave one account and reach the other. A pair in one currency adds up to nothing. Three cases need explaining:
  - Between the two posted dates, the total is out by the amount in transit.
  - A one-sided transfer changes net worth by its amount, because the other half is somewhere Stacktite can't see. If the other account is in Stacktite, importing its file puts the total right.
  - Between two currencies, each currency's total moves by its own amount. Nothing is converted.

  A side posted on or before its account's opening day is left out of that account's balance, like any other transaction.
- **If the two amounts differ, the difference is not spending.** It changes net worth, and a view can show it from the two amounts.
- **Until a likely pair is accepted, its sides count like any other transactions.** If neither is marked, the payment counts as money out and as money in. If only one is, the other still counts, so what was left over is wrong by the whole amount. A report on spending or cash flow therefore also says how many likely pairs are waiting in its period and what they add up to for each currency, so a view can say the figure may change.

## The starter category

Migration 5 gives every ledger the same ten categories in one insert into an empty table, so "Transfers" has id 9 in every ledger, and that id is never given to another category. The migration converts the category only if it is exactly the one migration 5 wrote: id 9, with the name `Transfers` and the key `transfers`.

```sql
INSERT INTO transfers (id)
    SELECT t.id FROM transactions t JOIN categories c ON c.id = t.category_id
    WHERE c.id = 9 AND c.name = 'Transfers' AND c.name_key = 'transfers';
UPDATE transactions SET transfer_id = id, category_id = NULL
    WHERE id IN (SELECT id FROM transfers);
DELETE FROM categories WHERE id = 9 AND name = 'Transfers' AND name_key = 'transfers';
```

This belongs to the migration that creates `transfers`, because the `UPDATE` relies on that table holding nothing else. That migration must also come before any other table refers to categories, and before a release in which the app can set a category.

- **Its transactions** each become a one-sided transfer that names no account. None is lost, and no amount changes. These transfers take their transactions' ids, so that SQL alone can match them up. Nothing may rely on that afterwards.
- **If the user removed the category,** nothing matches and nothing happens.
- **If the user removed it and made their own "Transfers",** that one has a higher id and is left alone, with its transactions.
- **If it was renamed,** it is the user's own category now, and is left alone. The app can't rename one today, but another SQLite tool can and may not know about the key, which is why the name is checked as well.

The category's id leaves a gap, which ADR-0004 allows. A new ledger runs the same migration, so it starts with nine categories. The next category a user creates gets the same swatch as before, because the swatch follows the highest id ever used.

## Considered options

How it is stored:

- **A category, as now.** A category says what money was spent on, and a transfer isn't spending. Every report would have to know one category by name or id, and the user can remove it. It also can't say which account the money went to, or which transaction is the other side.
- **A flag on the transaction, or on a category.** Totals would come out right, but the other side and the other account would still be missing.
- **Each side holding the id of the other.** That is two rows to keep in step, and they can disagree. A one-sided transfer would need more columns anyway.
- **A `transfers` table holding both transaction ids.** A transaction could then be the money out of one transfer and the money in of another, and no index could prevent it.
- **A separate table of sides.** It could hold one transfer for each transaction, but "no category on a side" and "sides in different accounts" would then compare two tables, which neither a `CHECK` nor an index can do.
- **One transaction in place of the two.** Each account's statement has its own line, and importing matches lines within one account ([ADR-0005](0005-each-stored-transaction-answers-for-one-line.md)).

What it can be:

- **Two sides always.** Money sent to a savings account that was never imported would count as spending for ever.
- **Creating the missing side in the other account.** Stacktite would be making up a transaction the bank never gave, and it would be counted twice when the real one arrived.
- **Keeping a category on a side.** The same transaction would then be both spending and not.
- **Refusing amounts that differ, even by hand.** The user knows it was a transfer. Leaving it as two one-sided transfers gives the same totals and loses the link.
- **Counting the difference as spending.** No transaction would stand behind the figure, and every figure must lead back to its transactions.

How it is found and undone:

- **Linking likely pairs automatically.** A wrong link hides real spending, and nothing on screen would say so.
- **Suggesting pairs whose amounts or currencies differ.** The app is offline and has no exchange rates, and a loose match on amounts would bury the real pairs.
- **Suggesting only uncategorised transactions.** There would be less to dismiss, but a transfer given a category before its other account was imported would never be found.
- **Storing the suggestions.** They follow from the transactions, so a stored list could only go out of date.
- **Bringing the old category back when the mark is taken off.** It could have been deleted or have become wrong since. The view's Undo, straight after the change, covers a slip.

What happens when a side goes:

- **Taking the mark off the side that stays.** It would silently become spending.
- **Refusing the undo or the delete while it touches a transfer.** The user would have to take marks off one at a time to correct a wrong import.
- **`ON DELETE CASCADE` or `SET NULL`.** Neither can name the account, and neither fires inside a migration (ADR-0004).

What to do with the starter category:

- **Clearing its transactions to uncategorised.** The user already said they were transfers.
- **Finding it by name alone, or by id alone.** The first would take a category the user made, and the second one they renamed.

## Consequences

- **Accepted: a fee taken out of the amount that arrives isn't counted as spending.** Splitting a transaction would solve it, and can come later.
- **Accepted: a payment wrongly marked as a transfer is missing from spending.** Only the user, a rule the user made, or the migration of the starter category can mark one, and the Ledger shows it as a transfer.
- **Accepted: spending is overstated while likely pairs wait in Review.** That is the price of never linking without asking, and reports say so.
- **Accepted: undoing an import forgets links and dismissals.** Importing the file again stores its transactions under new ids. A likely pair is suggested again, even one that was dismissed, and a pair that was linked by hand because its amounts or currencies differ has to be linked again.
- **Accepted: transactions in a "Transfers" category of the user's own still count as spending** until the user marks them.
- Importing never links anything. A line that matches a stored transaction leaves its transfer alone. A rule may mark a transaction as a one-sided transfer when rules exist, but may never link two. Who set a mark, the user or a rule, is for the rules to record.
- The transaction filter needs a way to leave transfers out, so that a spending figure can still be turned into the rows behind it.
- Any later way of deleting a transaction must follow the steps in "When a side goes".
- The four days are a constant in the ledger, so changing them needs no migration.
