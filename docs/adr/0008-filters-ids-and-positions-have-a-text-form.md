# Filters, transaction ids and page positions have a text form

**Status:** accepted 2026-12-26.

An AI client has to name the same transactions the app shows, and an answer it gives has to lead back to them. So a transaction filter, a transaction id and a position in the list must be able to leave the process as text and come back. Once such a text is in a saved chat or a link, Stacktite can't change what it means.

## The form

Each text is a letter for its kind, its parts, and a closing `z`, joined by dots:

| Kind | Example |
| --- | --- |
| Filter | `f.a12.d2026-11-01_2026-11-30.c7.qlantern_coffee.z` |
| Filter that matches everything | `f.z` |
| Transaction id | `t.1234.z` |
| Page position | `p.2026-12-12.345.z` |

A filter's parts each start with a letter: `a` for the account's id, `d` for the first and last day, `c` for the category's id or `none` for uncategorised, and `q` for the search. A part that isn't there puts no limit on the list. Parts are written in that order and read in any order, so two texts can mean the same filter: compare the filters, not the texts.

In a search, a space is `_`, ASCII letters, digits and `-` are themselves, and every other byte of the UTF-8 text is `~` and two lowercase hexadecimal digits. The text holds only characters that a URL never escapes.

## Rules

- **Invalid text is refused, never read as a wider filter.** Text that was cut short, a part given twice, a part this build doesn't know and a value that isn't written the way Stacktite writes it are all errors that say what is wrong. A wider filter would give an answer that looks right and isn't.
- **A new kind of filter gets a new letter.** The letters above keep their meaning for good. An older build refuses a text with a part it doesn't know.
- **The text says nothing about what exists.** A filter naming a deleted account or category reads back and matches nothing. The id of a deleted transaction reads back, and using it gives the ledger's usual error. Ids are never reused ([ADR-0004](0004-ids-are-never-reused.md)), so an old text can't come to mean something else.
- **A page position is a place in the list's order, not in one filter's list.** It works with any filter. Whoever hands one out should keep it with its filter, because a position used with another filter skips the rows before it.

## Considered options

- **JSON.** It is longer, has to be escaped in a URL, and can be written in many ways.
- **A URL query string.** `%` escapes are often escaped or unescaped once too often when a link is copied, and a query that lost its end is still a valid query.
- **An encoded blob, such as base64.** A person or a model couldn't read it, or notice that it names the wrong month.
- **No closing mark.** `f.a12` cut from `f.a12.c7` would read as a wider filter, and `t.12` cut from `t.1234` as another transaction.
- **Ignoring unknown parts.** An older build would show more rows than the text asked for, without saying so.
- **A version number.** Refusing unknown parts already keeps an old build from misreading a new text.

## Consequences

- A `TransactionId` shows as its text form everywhere, error messages included. The ids of accounts and categories are still plain numbers.
- What the search in a text matches can still change, because the text holds the words and not the rules for matching them.
- Changing or dropping a letter would break saved texts, so a test holds one example of each form.
