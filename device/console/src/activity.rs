//! The live activity in words: one sentence per event.
//!
//! The audit index records codes — a tool name, a status, an error kind — because it is a file a
//! machine reads. A person watching the console needs language, and the wording has to be the
//! console's, not the page's: two pages that say two different things about one call is how a
//! dashboard starts lying. Every event the live stream carries therefore gets its `sentence` here.
//!
//! Nothing in this module invents an event: it describes the call, from that call's own
//! arguments. When a call names no arguments it says less rather than guessing, and when a tool has
//! no template yet it says `Used \`tool.name\`` instead of pretending to know what the tool did.
//!
//! The Ops merge substrate and the evidence-detail readers retired with the Ops workspace (S5 P2)
//! and the console MCP/terminal proxies (S5 P3); what remains is the wording the audit writer and
//! the live event read.

mod describe;

pub(crate) use describe::line_sentence;
