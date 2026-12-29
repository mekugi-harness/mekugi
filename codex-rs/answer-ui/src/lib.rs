//! Provider-independent admission and streaming of inert answer views.
mod answer;
mod figure;
mod resolve;
mod revision;
mod ui;
pub use revision::{AnswerCompiler, Snapshot, Tail, Update};

pub use answer::{
    CompiledAnswer, ViewPatch, ViewStream, compile_answer, compile_answer_with_errors,
};
pub use figure::BarFigure;
pub use figure::BarItem;
pub use figure::CodeModeFigureUsage;
pub use figure::FIGURE_SCHEMA_VERSION;
pub use figure::FigureHelpKind;
pub use figure::FigureSpec;
pub use figure::MAX_FIGURE_JSON_BYTES;
pub use figure::TableCell;
pub use figure::TableFigure;
pub use figure::ValidatedFigure;
pub use figure::figure_contract;
pub use figure::figure_help;
pub use figure::figure_help_lookup;
pub use figure::format_figure_receipt;
pub use figure::validate_figure_json;
pub use figure::validate_figure_json_with_meta;
pub use figure::validate_figure_spec;
pub use resolve::{LocalRefResolver, parse_line_range, resolve_answer_refs, resolve_view_refs};
pub use ui::StreamingCompiler;
pub use ui::compile_ui;
pub use ui::compile_ui_counted;
pub use ui::compile_ui_template;
pub use ui::recover_ui;
