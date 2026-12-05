//! How long each stage of one trade took, as one log line, so the slow part shows:
//! `PopDEX open ETHUSDT: turn 0 ms, leverage read 95 ms, order sent 41 ms, ..., total 612 ms`.

use std::time::Instant;

pub struct Stages {
    start: Instant,
    last: Instant,
    parts: Vec<(String, u128)>,
    notes: Vec<String>,
}

impl Default for Stages {
    fn default() -> Self {
        Self::start()
    }
}

impl Stages {
    pub fn start() -> Self {
        let now = Instant::now();
        Self { start: now, last: now, parts: Vec::new(), notes: Vec::new() }
    }

    /// Ends the current stage: the time since the last mark is `name`'s.
    pub fn mark(&mut self, name: impl Into<String>) {
        let now = Instant::now();
        self.parts.push((name.into(), now.duration_since(self.last).as_millis()));
        self.last = now;
    }

    /// Something worth knowing next to the times (an order id, a retry), at the end.
    pub fn note(&mut self, note: impl Into<String>) {
        self.notes.push(note.into());
    }

    pub fn line(&self) -> String {
        line_of(&self.parts, self.start.elapsed().as_millis(), &self.notes)
    }
}

fn line_of(parts: &[(String, u128)], total_ms: u128, notes: &[String]) -> String {
    let mut out: Vec<String> = parts.iter().map(|(name, ms)| format!("{name} {ms} ms")).collect();
    out.push(format!("total {total_ms} ms"));
    let mut line = out.join(", ");
    if !notes.is_empty() {
        line.push_str("; ");
        line.push_str(&notes.join(", "));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_with_each_stage_the_total_and_the_notes() {
        let parts = vec![("leverage read".to_string(), 95), ("order sent".to_string(), 41)];
        assert_eq!(line_of(&parts, 140, &[]), "leverage read 95 ms, order sent 41 ms, total 140 ms");
        assert_eq!(line_of(&parts, 140, &["order 7".into()]), "leverage read 95 ms, order sent 41 ms, total 140 ms; order 7");
        assert_eq!(line_of(&[], 0, &[]), "total 0 ms");
    }

    #[test]
    fn marks_follow_one_another() {
        let mut t = Stages::start();
        t.mark("a");
        t.mark("b");
        assert_eq!(t.parts.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    }
}
