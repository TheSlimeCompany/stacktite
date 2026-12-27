# A rule never changes what the user set

**Status:** accepted 2026-12-27.

A rule puts transactions in a category, or marks them as a transfer, by the words in their payee. The user also does both by hand. So the ledger has to know who set each transaction, and which of several rules decides.

## Who set it

Each transaction records one of three things:

| | `set_by` | `rule_id` | Can a rule change it? |
| --- | --- | --- | --- |
| Nobody has | none | none | Yes |
| The user did | `hand` | none | Never |
| A rule did | `rule` | the rule, or none once it is deleted | Yes |

- **Clearing is a decision too.** A transaction the user cleared, or said is not a transfer, is set by hand although it has no category.
- **Choosing the category a rule had already chosen** makes it the user's.
- **Linking two sides of a transfer** makes both the user's, so a transfer a rule marked always has one side. A rule never links.
- **Everything categorised or marked before rules existed** counts as set by hand.

## Which rule decides

The rule with the longest words wins, because it says the most about the payee. Between two of the same length the newest wins. Two rules can't look for the same words. A rule that names an account isn't considered for that account's own transactions, since a transfer never names the account it is in.

The count a rule promises, the rule itself and the import all use one function to match.

## When a rule changes

- **Making one** can set earlier transactions: those it wins that the user hasn't set. That includes ones an older rule set.
- **Editing one** goes back over the transactions it set. Each goes to whichever rule wins it now, or back to uncategorised if none does. A rule is edited because it was wrong, so leaving its old results would keep the mistake.
- **Deleting one** leaves its transactions as they are. They stay open to other rules, so the user can delete a rule and make a better one.
- **Deleting its category** either moves the rule to the category its transactions move to, or deletes it with them.
- **Deleting the account it names** leaves the rule marking transfers that name no account.

Each of the first three can be undone as one change. The undo is refused if an import has used the rule since, because it would have to change transactions the user has never been told about.

## Keeping the write short

The payees are matched before the write begins, and their text never changes once stored. Inside the write the ledger checks that the rules are still the same, looks at any transactions added in between, and drops those the user has set since. Only if the rules changed does it match again.

## Considered options

- **Store nothing and let rules set only uncategorised transactions.** A transaction the user cleared would be filled again, and editing a rule couldn't tell which transactions were its own.
- **Work out rule categories whenever they are read.** Nothing would need updating, but every report would match every payee against every rule, and other tools reading the file would see no categories.
- **Let the user order the rules.** It is more to keep right for little gain. The longest words already put "LANTERN COFFEE" before "LANTERN".
- **Protect transactions left by a deleted rule.** The user would then have to clear each one before a better rule could set it.

## Consequences

- Any new way of setting a category must say who set it. Accepting an AI client's proposal counts as setting it by hand.
- Undoing an import and importing the file again gives the same categories from the rules, but not those set by hand.
