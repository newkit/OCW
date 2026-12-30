//! One press, one payment, also when the answer gets lost (spec 14 Phase 4,
//! 4T stage 4). The backend gives a repeated request with the same
//! idempotency key its first answer and changes nothing, so the app may ask
//! again – with the **same** key: by itself a few times ([`AGAIN_S`]), and
//! when the rider presses once more after it gave up ([`Once::send`]). Pure:
//! the desktop's account thread and the browser's page drive it.

use crate::workshop::{Action, Garage};

/// After a lost answer the same request goes out again, so many seconds
/// later each time; then the app gives up and says [`NO_ANSWER`].
pub const AGAIN_S: [f64; 2] = [1.0, 4.0];

/// Without an answer for so long (s) a request counts as lost, in the
/// desktop app and in the browser (whose `fetch()` alone waits for ever).
pub const ANSWER_S: u32 = 20;

/// What the rider reads then: nobody knows whether it was done.
pub const NO_ANSWER: &str = "No answer from your account. It may have been done: your garage shows it as soon as the account answers. Pressing again never pays twice.";

/// A request on its way.
#[derive(Debug, Clone, PartialEq)]
pub struct Sent {
    pub id: u64,
    pub action: Action,
    /// Its idempotency key: the same for every try.
    pub key: String,
    /// The tries whose answer got lost.
    pub lost: usize,
}

/// What nobody answered: the action, its key and the garage as it was known.
#[derive(Debug, Clone, PartialEq)]
struct Open {
    action: Action,
    key: String,
    garage: Option<Garage>,
}

/// The requests of one account that may have been done without the app
/// knowing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Once {
    open: Vec<Open>,
}

impl Once {
    /// The request for `action`: with the key it had when its answer got
    /// lost, else with `fresh`.
    pub fn send(&self, id: u64, action: Action, fresh: String) -> Sent {
        let key = self
            .open
            .iter()
            .find(|o| o.action == action)
            .map_or(fresh, |o| o.key.clone());
        Sent {
            id,
            action,
            key,
            lost: 0,
        }
    }

    /// The answer of `sent` got lost: when to send it again (s), or `None` –
    /// given up, its key kept with `garage` as last known.
    pub fn lost(&mut self, sent: &mut Sent, garage: Option<&Garage>) -> Option<f64> {
        sent.lost += 1;
        if let Some(wait) = AGAIN_S.get(sent.lost - 1) {
            return Some(*wait);
        }
        if !self.open.iter().any(|o| o.key == sent.key) {
            self.open.push(Open {
                action: sent.action.clone(),
                key: sent.key.clone(),
                garage: garage.cloned(),
            });
        }
        None
    }

    /// The backend answered `sent` (done or refused).
    pub fn answered(&mut self, sent: &Sent) {
        self.open.retain(|o| o.key != sent.key);
    }

    /// The account's garage as it is now: where it changed, what was open is
    /// in it, and the same press is a new one. (Unchanged, it may still be on
    /// its way: the key stays.)
    pub fn synced(&mut self, garage: &Garage) {
        self.open.retain(|o| o.garage.as_ref() == Some(garage));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repair() -> Action {
        Action::Repair {
            bike: "road".into(),
            part: None,
        }
    }

    #[test]
    fn a_lost_answer_is_asked_for_with_the_same_key() {
        let mut once = Once::default();
        let g = Garage::starter("Ada Rider");
        let mut s = once.send(1, repair(), "a".into());
        for wait in AGAIN_S {
            assert_eq!(once.lost(&mut s, Some(&g)), Some(wait));
            assert_eq!(s.key, "a");
        }
        assert_eq!(once.lost(&mut s, Some(&g)), None, "given up");
        // Pressed again: the same request; another action has its own key.
        assert_eq!(once.send(2, repair(), "b".into()).key, "a");
        let other = Action::Sell { item: 3 };
        assert_eq!(once.send(3, other, "c".into()).key, "c");
        // The garage as it was: it may still arrive.
        once.synced(&g);
        assert_eq!(once.send(4, repair(), "d".into()).key, "a");
        // The answer came: the next press is a new one.
        let s = once.send(5, repair(), "e".into());
        once.answered(&s);
        assert_eq!(once.send(6, repair(), "f".into()).key, "f");
    }

    #[test]
    fn a_changed_garage_ends_it() {
        let mut once = Once::default();
        let mut g = Garage::starter("Ada Rider");
        let mut s = once.send(1, repair(), "a".into());
        while once.lost(&mut s, Some(&g)).is_some() {}
        g.next_item += 1;
        once.synced(&g);
        assert_eq!(once.send(2, repair(), "b".into()).key, "b");
    }
}
