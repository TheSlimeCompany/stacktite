use gpui::{App, Context, Entity, Subscription, prelude::*};
use stacktite_ledger::Period;

use super::model::Scope;
use super::wanted;
use crate::period::AppPeriod;
use crate::watch::{Freshness, LedgerWatch};

pub struct ReviewCount {
    watch: Entity<LedgerWatch>,
    period: Entity<AppPeriod>,
    count: usize,
    freshness: Freshness,
    _subscriptions: [Subscription; 2],
}

impl ReviewCount {
    pub fn new(
        watch: Entity<LedgerWatch>,
        period: Entity<AppPeriod>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = [
            cx.observe(&watch, |review: &mut Self, watch, cx| {
                if let Some(latest) = watch.read(cx).revision()
                    && review.freshness.changed(latest)
                {
                    review.load(cx);
                }
            }),
            cx.observe(&period, |review: &mut Self, _, cx| {
                if review.freshness.start() {
                    review.load(cx);
                }
            }),
        ];
        let mut review = ReviewCount {
            watch,
            period,
            count: 0,
            freshness: Freshness::default(),
            _subscriptions: subscriptions,
        };
        if review.freshness.start() {
            review.load(cx);
        }
        review
    }

    pub fn count(&self) -> usize {
        self.count
    }

    fn wanted(&self, cx: &App) -> Option<Option<Period>> {
        wanted(self.period.read(cx)).map(Scope::asks_for)
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let ledger = self.watch.read(cx).ledger().clone();
        let asked = self.wanted(cx);
        cx.spawn(async move |this, cx| {
            let (before, result) = cx
                .background_spawn(async move {
                    let before = ledger.revision().ok();
                    let review = asked.map(|period| ledger.review(period, 0));
                    (before, review.transpose())
                })
                .await;
            this.update(cx, |review, cx| {
                let (read_at, count) = match result {
                    Ok(Some((revision, read))) => (Some(revision), read.count),
                    Ok(None) | Err(_) => (before, 0),
                };
                let again = review.freshness.loaded(read_at);
                if review.wanted(cx) != asked {
                    if again || review.freshness.start() {
                        review.load(cx);
                    }
                    return;
                }
                if review.count != count {
                    review.count = count;
                    cx.notify();
                }
                if again {
                    review.load(cx);
                }
            })
            .ok();
        })
        .detach();
    }
}
