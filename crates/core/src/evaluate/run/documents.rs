//! Documents: each claim's sources, clocks and facts, records against their
//! seals, and `upstream-stale`.

mod finish;
mod lineage;
mod plan;
mod propagate;

pub(super) use finish::Finisher;
pub(super) use lineage::{
	Elsewhere, add_former_sites, local_lockfile_site, sites,
};
pub(super) use plan::Planner;
pub(super) use propagate::propagate;

use super::clocks::Slot;
use super::model::{RecordCheck, SourceReport, UnattestedPattern};
use crate::claims::Claim;
use crate::config::Resolved;
use crate::evaluate::schedule::{EffectiveSchedule, Recurrence};
use crate::evaluate::settings::EffectiveSettings;
use crate::model::Rule;

/// Where a config writes a document's reread schedule.
const REREAD_FIELD: &str = "schedule.reread";

/// One claim, ready for its clocks to be answered.
pub(super) struct DocumentPlan<'a> {
	claim: &'a Claim,
	settings: EffectiveSettings,
	scoped: Vec<Resolved<Rule>>,
	schedule: Option<EffectiveSchedule>,
	/// The validated reread schedule of a live document, if it has one.
	reread: Option<Recurrence>,
	body: Body,
}

/// What is checked for a claim.
enum Body {
	/// A sealed record, already checked.
	Record(RecordCheck),
	/// A live obligation, whose clocks are pending.
	Live {
		/// The declaration's clock, and what it is for.
		declared: DeclaredClock,
		/// Each source, with its pending clock.
		sources: Vec<Pending>,
		/// Each pattern that matches no file and was never reviewed, with its
		/// pending clock, which it lacks in an unattested document.
		unattested_patterns: Vec<(UnattestedPattern, Option<Slot>)>,
	},
}

/// Whether a live document needs its declaration's clock, and for what.
enum DeclaredClock {
	/// The document has never been reviewed. The declaration's clock is its
	/// change clock, and the start of a reread schedule.
	Unattested(Slot),
	/// The document has been reviewed but never reread, and its reread
	/// schedule counts from the declaration's clock.
	NeverReread(Slot),
	/// The document needs no declaration's clock.
	Unneeded,
}

/// A source whose clock may be pending.
struct Pending {
	report: SourceReport,
	slot: Option<Slot>,
	/// The declaration's field that names the source.
	field: String,
}
