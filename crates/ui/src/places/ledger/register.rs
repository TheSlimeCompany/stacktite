use std::collections::HashMap;

use gpui::{Rgba, SharedString};
use stacktite_core::{Account, Date, Month, MonthRange};
use stacktite_ledger::{
    AccountFigures, AccountId, CategoryFilter, CategoryId, Error, Ledger, Revision, StoredCategory,
    StoredTransaction, TransactionCursor, TransactionFilter, TransactionId, TransactionTotals,
    TransferSide,
};

use super::figures::{self, Matched, Shown};
use super::filtering::in_any_period;
use super::selection::Keyed;
use super::{PAGE_SIZE, date_label, description};
use crate::money;
use crate::places::accounts;
use crate::theme;
use crate::transfer_menu::{self, Direction};

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Category {
    Uncategorised,
    Named {
        id: CategoryId,
        name: SharedString,
        swatch: Rgba,
    },
    Transfer {
        label: SharedString,
        side: TransferSide,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Row {
    pub(super) id: TransactionId,
    pub(super) posted: Date,
    pub(super) held_in: AccountId,
    pub(super) date: SharedString,
    pub(super) description: SharedString,
    pub(super) category: Category,
    pub(super) account: SharedString,
    pub(super) amount: SharedString,
    pub(super) direction: Direction,
}

impl Keyed for Row {
    type Id = TransactionId;

    fn id(&self) -> TransactionId {
        self.id
    }
}

impl Row {
    fn new(stored: &StoredTransaction, names: &Names, this_year: u16) -> Self {
        let transaction = &stored.transaction;
        let direction = Direction::of(transaction.amount.minor());
        Row {
            id: stored.id,
            posted: transaction.posted,
            held_in: stored.account,
            date: date_label(transaction.posted, this_year).into(),
            description: description(transaction),
            category: names.category_of(stored, direction),
            account: names
                .accounts
                .get(&stored.account)
                .cloned()
                .unwrap_or_default(),
            amount: money::format(transaction.amount).into(),
            direction,
        }
    }

    pub(super) fn position(&self) -> Position {
        (self.posted, self.id)
    }

    pub(super) fn category_id(&self) -> Option<CategoryId> {
        match self.category {
            Category::Named { id, .. } => Some(id),
            Category::Uncategorised | Category::Transfer { .. } => None,
        }
    }

    pub(super) fn transfer(&self) -> Option<TransferSide> {
        match self.category {
            Category::Transfer { side, .. } => Some(side),
            Category::Uncategorised | Category::Named { .. } => None,
        }
    }

    pub(super) fn has_both_sides(&self) -> bool {
        self.transfer()
            .is_some_and(|side| side.other_side.is_some())
    }
}

pub(super) type Position = (Date, TransactionId);

#[derive(Debug)]
struct Names {
    accounts: HashMap<AccountId, SharedString>,
    categories: HashMap<CategoryId, (SharedString, Rgba)>,
}

impl Names {
    fn category_of(&self, stored: &StoredTransaction, direction: Direction) -> Category {
        if let Some(side) = stored.transfer {
            let account = side
                .other_account
                .and_then(|other| self.accounts.get(&other))
                .map(|name| &**name);
            return Category::Transfer {
                label: transfer_menu::label(direction, account),
                side,
            };
        }
        let named = stored
            .category
            .and_then(|id| Some((id, self.categories.get(&id)?)));
        match named {
            Some((id, (name, swatch))) => Category::Named {
                id,
                name: name.clone(),
                swatch: *swatch,
            },
            None => Category::Uncategorised,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Figures {
    pub(super) name: SharedString,
    pub(super) detail: SharedString,
    pub(super) balance: SharedString,
    pub(super) money_in: SharedString,
    pub(super) money_out: SharedString,
    pub(super) last_import: SharedString,
}

impl Figures {
    fn new(figures: &AccountFigures, this_year: u16) -> Self {
        let account = &figures.account.account;
        Figures {
            name: account.name().to_owned().into(),
            detail: accounts::detail(account),
            balance: money::format_figure(figures.account.balance).into(),
            money_in: money::format_figure(figures.money_in).into(),
            money_out: money::format_figure_unsigned(figures.money_out).into(),
            last_import: figures
                .last_import
                .map_or("Never".into(), |on| date_label(on, this_year).into()),
        }
    }
}

#[derive(Debug)]
pub(super) struct Register {
    pub(super) filter: TransactionFilter,
    pub(super) all_time: bool,
    pub(super) account: Option<Account>,
    pub(super) figures: Option<Figures>,
    pub(super) category_figures: Vec<Shown>,
    pub(super) matched: Matched,
    pub(super) revision: Revision,
    pub(super) rows: Vec<Row>,
    pub(super) reads_as_far: bool,
    pub(super) outside_period: bool,
    pub(super) next: Option<TransactionCursor>,
    pub(super) accounts: Vec<(AccountId, SharedString)>,
    pub(super) categories: Vec<StoredCategory>,
    names: Names,
    totals: TransactionTotals,
    this_year: u16,
    pub(super) stalled: Option<SharedString>,
    stale: bool,
}

impl Register {
    pub(super) fn read(
        ledger: &Ledger,
        filter: TransactionFilter,
        as_far_as: Option<Position>,
        this_year: u16,
    ) -> stacktite_ledger::Result<Self> {
        let (revision, first) = ledger.list_transactions(&filter, None, PAGE_SIZE)?;
        let mut transactions = first.transactions;
        let mut next = first.next;
        let mut reads_as_far = true;
        while let Some(after) = next
            && as_far_as.is_some_and(|reach| {
                transactions
                    .last()
                    .is_some_and(|last| (last.transaction.posted, last.id) > reach)
            })
        {
            let (read_at, page) = ledger.list_transactions(&filter, Some(after), PAGE_SIZE)?;
            if read_at != revision {
                reads_as_far = false;
                break;
            }
            transactions.extend(page.transactions);
            next = page.next;
        }
        let (account, figures) = match filter.account {
            Some(account) => {
                let (_, figures) = ledger.account_figures(account, filter.period)?;
                let shown = Figures::new(&figures, this_year);
                (Some(figures.account.account), Some(shown))
            }
            None => (None, None),
        };
        let outside_period = transactions.is_empty()
            && filter.period.is_some()
            && has_transactions_in_any_month(ledger, &filter)?;
        let (_, accounts) = ledger.list_accounts()?;
        let accounts: Vec<(AccountId, SharedString)> = accounts
            .into_iter()
            .map(|stored| (stored.id, stored.account.name().to_owned().into()))
            .collect();
        let (_, categories) = ledger.list_categories()?;
        if let Some(CategoryFilter::In(category)) = filter.category
            && !categories.iter().any(|stored| stored.id == category)
        {
            return Err(Error::UnknownCategory(category));
        }
        let (_, totals) = ledger.transaction_totals(&filter)?;
        let names = Names {
            accounts: accounts.iter().cloned().collect(),
            categories: categories
                .iter()
                .map(|stored| {
                    let name = stored.category.name.as_str().to_owned().into();
                    (stored.id, (name, theme::swatch(stored.category.swatch)))
                })
                .collect(),
        };
        let rows = transactions
            .iter()
            .map(|stored| Row::new(stored, &names, this_year))
            .collect();
        Ok(Register {
            filter,
            all_time: false,
            account,
            figures,
            category_figures: Vec::new(),
            matched: Matched::new(&totals),
            totals,
            revision,
            rows,
            reads_as_far,
            outside_period,
            next,
            accounts,
            categories,
            names,
            this_year,
            stalled: None,
            stale: false,
        })
    }

    pub(super) fn for_all_time(mut self, all_time: bool) -> Self {
        self.all_time = all_time;
        self
    }

    pub(super) fn with_category_figures(
        mut self,
        ledger: &Ledger,
        now: Month,
    ) -> stacktite_ledger::Result<Self> {
        self.category_figures =
            figures::for_category(ledger, &self.filter, &self.categories, &self.totals, now)?;
        Ok(self)
    }

    pub(super) fn lists_the_same_as(&self, filter: &TransactionFilter, all_time: bool) -> bool {
        self.filter == *filter
            || (self.all_time && all_time && in_any_period(&self.filter) == in_any_period(filter))
    }

    pub(super) fn is_ahead_of_the_period(&self) -> bool {
        self.filter.period.is_none() && !self.rows.is_empty()
    }

    pub(super) fn months(&self) -> Option<MonthRange> {
        let period = self.filter.period?;
        Some(MonthRange::between(
            Month::from(period.first()),
            Month::from(period.last()),
        ))
    }

    pub(super) fn wants_more(&self) -> bool {
        self.next.is_some() && self.stalled.is_none() && !self.stale
    }

    pub(super) fn append(
        &mut self,
        read_at: Revision,
        transactions: &[StoredTransaction],
        next: Option<TransactionCursor>,
    ) -> bool {
        if read_at != self.revision {
            self.stale = true;
            return false;
        }
        self.rows.extend(
            transactions
                .iter()
                .map(|stored| Row::new(stored, &self.names, self.this_year)),
        );
        self.next = next;
        true
    }
}

fn has_transactions_in_any_month(
    ledger: &Ledger,
    filter: &TransactionFilter,
) -> stacktite_ledger::Result<bool> {
    let any_month = TransactionFilter {
        period: None,
        ..filter.clone()
    };
    let (_, page) = ledger.list_transactions(&any_month, None, 1)?;
    Ok(!page.transactions.is_empty())
}

#[cfg(test)]
pub(super) mod tests;
