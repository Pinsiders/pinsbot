//! The two queues every mention goes through, one of each for all posts and all people:
//!
//! 1. **Trades**, earliest post first. The workers take them as fast as they free up. The one
//!    rule: a person's commands never run at the same time (a `close` never runs before the
//!    `long` it closes); a worker that meets a post from someone whose last command is still
//!    running takes the next post instead.
//! 2. **Replies**, in the order the trades were done, one person's one at a time (so they read
//!    in order under their posts) and different people's at once. One worker only ever
//!    replies. The trade workers help only while no trade waits that they may run, and look at
//!    the trades first again after each reply, so a new post always goes before a reply.
//!
//! This is the data; the workers are in `pipeline.rs`.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::{Mutex, Once};

use tokio::sync::Notify;

pub struct Queues<T, R> {
    /// (post time in ms, arrival) -> (author, job)
    trades: BTreeMap<(i64, u64), (String, T)>,
    arrivals: u64,
    /// Authors with a trade running.
    busy: HashSet<String>,
    /// (author, reply), in the order the trades were done.
    replies: VecDeque<(String, R)>,
    /// Authors with a reply being sent.
    replying: HashSet<String>,
}

impl<T, R> Default for Queues<T, R> {
    fn default() -> Self {
        Self { trades: BTreeMap::new(), arrivals: 0, busy: HashSet::new(), replies: VecDeque::new(), replying: HashSet::new() }
    }
}

impl<T, R> Queues<T, R> {
    /// Queues a trade by the time it was posted.
    pub fn push_trade(&mut self, posted_ms: i64, author: &str, job: T) {
        self.arrivals += 1;
        self.trades.insert((posted_ms, self.arrivals), (author.to_string(), job));
    }

    /// The earliest-posted trade whose author has none running, with its author, who is now
    /// busy until [`Queues::trade_done`].
    pub fn next_trade(&mut self) -> Option<(String, T)> {
        let key = *self.trades.iter().find(|(_, (author, _))| !self.busy.contains(author))?.0;
        let (author, job) = self.trades.remove(&key)?;
        self.busy.insert(author.clone());
        Some((author, job))
    }

    pub fn trade_done(&mut self, author: &str) {
        self.busy.remove(author);
    }

    pub fn push_reply(&mut self, author: &str, reply: R) {
        self.replies.push_back((author.to_string(), reply));
    }

    /// The oldest reply whose author has none being sent, with its author, who is now
    /// replying until [`Queues::reply_done`].
    pub fn next_reply(&mut self) -> Option<(String, R)> {
        let at = self.replies.iter().position(|(author, _)| !self.replying.contains(author))?;
        let (author, reply) = self.replies.remove(at)?;
        self.replying.insert(author.clone());
        Some((author, reply))
    }

    pub fn reply_done(&mut self, author: &str) {
        self.replying.remove(author);
    }

    /// Trades queued (not yet taken by a worker).
    pub fn trades_waiting(&self) -> usize {
        self.trades.len()
    }

    /// (trades queued or running, replies queued or being sent): (0, 0) when all is done.
    pub fn in_flight(&self) -> (usize, usize) {
        (self.trades.len() + self.busy.len(), self.replies.len() + self.replying.len())
    }
}

/// The queues and what wakes their workers.
pub struct Lanes<T, R> {
    pub queues: Mutex<Queues<T, R>>,
    /// A trade or a reply for the shared workers.
    pub work: Notify,
    /// A reply for the reply worker.
    pub reply: Notify,
    /// The workers start with the first mention.
    pub started: Once,
}

impl<T, R> Default for Lanes<T, R> {
    fn default() -> Self {
        Self { queues: Mutex::new(Queues::default()), work: Notify::new(), reply: Notify::new(), started: Once::new() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trades_go_earliest_post_first_and_one_person_at_a_time() {
        let mut q: Queues<&str, ()> = Queues::default();
        q.push_trade(300, "ana", "ana close");
        q.push_trade(100, "ana", "ana long");
        q.push_trade(200, "bob", "bob long");
        // the earliest post first, whatever order they arrived in
        assert_eq!(q.next_trade(), Some(("ana".into(), "ana long")));
        // ana's close waits for her long; bob's post goes meanwhile
        assert_eq!(q.next_trade(), Some(("bob".into(), "bob long")));
        assert_eq!(q.next_trade(), None, "ana is busy and nothing else waits");
        assert_eq!(q.trades_waiting(), 1);
        assert_eq!(q.in_flight(), (3, 0), "one queued, two running");
        q.trade_done("ana");
        assert_eq!(q.next_trade(), Some(("ana".into(), "ana close")));
        assert_eq!(q.trades_waiting(), 0);
        q.trade_done("ana");
        q.trade_done("bob");
        assert_eq!(q.in_flight(), (0, 0));
    }

    #[test]
    fn posts_with_the_same_time_keep_their_arrival_order() {
        let mut q: Queues<u8, ()> = Queues::default();
        q.push_trade(100, "a", 1);
        q.push_trade(100, "b", 2);
        assert_eq!(q.next_trade().map(|t| t.1), Some(1));
        assert_eq!(q.next_trade().map(|t| t.1), Some(2));
    }

    #[test]
    fn replies_go_in_order_one_person_at_a_time() {
        let mut q: Queues<(), &str> = Queues::default();
        q.push_reply("ana", "ana long");
        q.push_reply("ana", "ana close");
        q.push_reply("bob", "bob long");
        assert_eq!(q.next_reply(), Some(("ana".into(), "ana long")));
        // ana's second reply waits for her first; bob's goes meanwhile
        assert_eq!(q.next_reply(), Some(("bob".into(), "bob long")));
        assert_eq!(q.next_reply(), None);
        q.reply_done("ana");
        assert_eq!(q.next_reply(), Some(("ana".into(), "ana close")));
    }
}
