//! What the programs beside an agent ask of the core: `feresa-core mcp` and `feresa-core on`. They
//! run on across an update, so a core answers those of older versions too.

use crate::*;

/// The oldest `PROTOCOL_VERSION` of theirs a core still answers. Raising it takes Feresa's tools
/// from every agent that has run since before.
pub const OLDEST_AGENT_PROTOCOL: u32 = 6;

/// The message of every request a core answers while it makes way for the next one. None of them
/// was done.
pub const UPDATING: &str = "Feresa is updating.";
/// The message for a request with a `once` that was begun before and never answered.
pub const MAYBE_DONE: &str = "Feresa has no answer to this. It may have been done, in whole or in part. Look at how things stand before you do it again.";

/// A method these programs call. Each has recorded samples in `tests/golden/agent_calls.json`.
pub trait AgentCall: Method {
    /// Whether it does something, and so must not be done twice.
    fn acts(params: &Self::Params) -> bool;
}

pub trait AgentCallVisitor {
    fn visit<M: AgentCall>(&mut self);
}

macro_rules! agent_calls {
    ($($method:ident: $acts:expr;)*) => {
        $(
            impl AgentCall for $method {
                fn acts(params: &Self::Params) -> bool {
                    let acts: fn(&Self::Params) -> bool = $acts;
                    acts(params)
                }
            }
        )*

        /// Visits every one, so whatever is built from it cannot miss one.
        pub fn visit_agent_calls(visitor: &mut impl AgentCallVisitor) {
            $(visitor.visit::<$method>();)*
        }
    };
}

agent_calls! {
    Hello: |_| false;
    DraftCreate: |_| true;
    DraftGet: |_| false;
    DraftUpdate: |_| true;
    DraftPost: |_| true;
    DraftPostFound: |_| true;
    LocalIssuesRead: |_| false;
    LocalIssueUpdate: |_| true;
    GithubChangeIssue: |_| true;
    GithubRead: |_| false;
    SkillPropose: |_| true;
    ProjectPropose: |_| true;
    SessionFinish: |_| true;
    TripFixed: |_| true;
    LandingAsk: |_| true;
    AfterMergePropose: |_| true;
    FolderAsk: |_| true;
    FileAsk: |_| true;
    DeviceList: |_| false;
    DeviceRun: |_| true;
    ThreadGet: |_| false;
    SessionMoveCheck: |_| false;
    SessionMove: |_| true;
    ProgramsList: |_| false;
    ProgramStop: |_| true;
    PhoneLogRead: |_| false;
    PhoneStatusGet: |_| false;
    BrowserUse: |asked| match asked.task {
        PageTask::Open { .. } | PageTask::Act { .. } | PageTask::Script { .. } => true,
        PageTask::Read { .. } | PageTask::Screenshot { .. } | PageTask::Log { .. } => false,
    };
    SimulatorUse: |asked| match asked.task {
        SimulatorTask::Open { .. } | SimulatorTask::Act { .. } => true,
        SimulatorTask::Look {} => false,
    };
    ScreenUse: |asked| match asked.task {
        ScreenTask::Open { .. } | ScreenTask::Act { .. } => true,
        ScreenTask::Look {} => false,
    };
    AppUse: |asked| match asked.task {
        AppTask::Open { .. } | AppTask::Act { .. } => true,
        AppTask::Look { .. } => false,
    };
}
