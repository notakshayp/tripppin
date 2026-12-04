//! What a model can do, found out from the model itself rather than kept in a table: its
//! context and the most it may write, whether it calls tools or reasons. The harness reads
//! these to decide how much help to give it (`Tier`) and how much room to leave for a reply.

/// Where the numbers came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The server or the provider's model list said so.
    Reported,
    /// Nobody said; a guess from the provider (the last-resort table) or from the context.
    Assumed,
}

/// A model's abilities, as far as they are known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// Context window in tokens.
    pub context: usize,
    /// The most tokens one reply may have; 0 when not reported.
    pub max_output: usize,
    /// Reported to support tool calls.
    pub tools: bool,
    /// Reported to think before it answers.
    pub reasoning: bool,
    /// Whether `context` was reported or guessed.
    pub source: Source,
}

/// How much scaffolding the harness gives: a small model gets every reminder; a large one is
/// trusted to keep track itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Small,
    Large,
}

impl Tier {
    pub fn label(self) -> &'static str {
        match self {
            Tier::Small => "SMALL",
            Tier::Large => "LARGE",
        }
    }
}

/// The most a reply is budgeted for, whatever the model could write.
const MAX_REPLY: usize = 32_768;
const MIN_REPLY: usize = 1_024;

impl Capabilities {
    /// What the harness assumes when it knows nothing but a context size.
    pub fn assumed(context: usize) -> Self {
        Capabilities { context, max_output: 0, tools: false, reasoning: false, source: Source::Assumed }
    }

    /// The most one reply may run to, which the agent keeps free in the context. The model's
    /// reported maximum (at most half the context), else a quarter of the context.
    pub fn reply_tokens(&self) -> usize {
        if self.max_output > 0 {
            return self.max_output.min(self.context / 2).clamp(MIN_REPLY, MAX_REPLY);
        }
        (self.context / 4).clamp(MIN_REPLY, MAX_REPLY)
    }

    /// Which harness mode fits. `remote` is a cloud or other server, not the model on this
    /// computer (which is Small unless it was started with a long context).
    pub fn tier(&self, remote: bool) -> Tier {
        let large = if remote {
            (self.context >= 100_000 && self.tools && self.source == Source::Reported)
                || (self.max_output >= 8_192 && self.context >= 32_768)
        } else {
            self.context >= 64_000
        };
        if large { Tier::Large } else { Tier::Small }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps(context: usize, max_output: usize, tools: bool, source: Source) -> Capabilities {
        Capabilities { context, max_output, tools, reasoning: false, source }
    }

    #[test]
    fn a_reported_maximum_sets_the_reply_cap() {
        assert_eq!(caps(200_000, 16_384, true, Source::Reported).reply_tokens(), 16_384);
        // Never more than half the context, or more than is worth keeping free.
        assert_eq!(caps(8_192, 16_384, true, Source::Reported).reply_tokens(), 4_096);
        assert_eq!(caps(1_000_000, 128_000, true, Source::Reported).reply_tokens(), 32_768);
    }

    #[test]
    fn without_a_maximum_it_is_a_quarter_of_the_context() {
        assert_eq!(Capabilities::assumed(32_768).reply_tokens(), 8_192);
        assert_eq!(Capabilities::assumed(2_048).reply_tokens(), 1_024);
        assert_eq!(Capabilities::assumed(1_000_000).reply_tokens(), 32_768);
    }

    #[test]
    fn tiers_follow_what_is_known() {
        // Local: small unless the server was given a long context.
        assert_eq!(caps(32_768, 0, true, Source::Reported).tier(false), Tier::Small);
        assert_eq!(caps(65_536, 0, true, Source::Reported).tier(false), Tier::Large);
        // Remote: a long context with tools reported, or a big reported output.
        assert_eq!(caps(200_000, 0, true, Source::Reported).tier(true), Tier::Large);
        assert_eq!(caps(200_000, 0, false, Source::Reported).tier(true), Tier::Small);
        assert_eq!(caps(200_000, 0, true, Source::Assumed).tier(true), Tier::Small);
        assert_eq!(caps(200_000, 64_000, false, Source::Reported).tier(true), Tier::Large);
        assert_eq!(caps(32_768, 4_096, true, Source::Reported).tier(true), Tier::Small);
        assert_eq!(Capabilities::assumed(131_072).tier(true), Tier::Small);
    }
}
