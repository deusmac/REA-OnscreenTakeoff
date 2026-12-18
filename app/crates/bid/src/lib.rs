//! Bidding engine (Phase 3a, `docs/spec/quickbid-features.md`).
//!
//! Prices takeoff Condition quantities with items (material and labor), subs, equipment
//! and other costs, then applies indirect expenses and markups per CSI section and bid
//! level markups to reach a selling price. Behavior is described in our own words from
//! public documentation; every rule cites its ledger ID and so do its tests. Pure math,
//! no UI. Excel output goes through `rea-export` (`report` module).

pub mod alternates;
pub mod change_orders;
pub mod estimate;
pub mod exports;
pub mod labor;
pub mod markup;
pub mod materials;
pub mod qbp;
pub mod qty;
pub mod report;
pub mod sov;
pub mod supplier;
pub mod takeoff;

pub use alternates::{
    price_with_alternates, Alternate, AlternateKind, AlternatePrice, AlternatesResult,
};
pub use change_orders::{
    price_change_orders, ChangeOrder, ChangeOrderLog, ChangeOrderPrice, CoStatus, QtyDelta,
};
pub use estimate::{
    Assembly, Charge, Condition, ConditionResult, Estimate, InsertMode, Item, LaborSpec, Line,
    LineResult, MaterialPrice, Options, Priced, Sub,
};
pub use exports::{budget_csv, payroll_csv, BudgetKey};
pub use markup::{Category, MarkupMethod, PerCategory, SectionMarkup};
pub use materials::{
    swap_material, Component, ContainerRound, MaterialRef, MaterialTotal, MaterialUse, Mixture,
    SwapReport, SwapScope, UseKind, Variant,
};
pub use qbp::{from_qbp, from_qbp_with, ImportReport, QbpError, QbpMapping, Skipped};
pub use qty::{QtyMethod, QtySource, Uom};
pub use report::CoverLetter;
pub use sov::{schedule_of_values, split_whole_dollars, SovGroup, SovLine};
pub use supplier::{
    apply_quotes, compare, request_list, ApplyChoice, ApplyReport, Comparison, QuoteBook,
    RequestGroup, SupplierQuote,
};

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum BidError {
    #[error("{0} is not a number")]
    NotANumber(&'static str),
    #[error("waste cannot be negative")]
    NegativeWaste,
    #[error("on-center spacing is zero; set it or use a continuous method")]
    ZeroOnCenter,
    #[error("quantity x height needs an EA, IN, LF or LY item, not {0:?}")]
    QtyTimesHeightUom(Uom),
    #[error("production is zero or missing")]
    ZeroProduction,
    #[error("payroll class {0} has more than eight burdens")]
    TooManyBurdens(String),
    #[error("payroll class {0} has a zero base wage")]
    ZeroBaseWage(String),
    #[error("unknown payroll class {0}")]
    UnknownPayrollClass(String),
    #[error("unknown item {0}")]
    UnknownItem(String),
    #[error("item {0} has a zero price unit or container size")]
    BadPricePer(String),
    #[error("gross markup of {0}% cannot be 100% or more")]
    GrossMarkupTooHigh(f64),
    #[error("indirect expense {0} must post to material or labor")]
    IndirectCategory(String),
    #[error("additional markup row {row} refers to row {target}, which is not above it")]
    ForwardMarkupRow { row: usize, target: usize },
    #[error("that selling price needs a negative profit")]
    NegativeProfit,
    #[error("there is no cost to mark up")]
    NothingToMarkUp,
    #[error("{condition}, item {item}: {source}")]
    Line {
        condition: String,
        item: String,
        source: Box<BidError>,
    },
    #[error("there is no Condition number {0}")]
    UnknownCondition(i64),
    #[error("Condition {0} is in more than one alternate")]
    ConditionInTwoAlternates(i64),
    #[error("Condition number {0} is already used")]
    DuplicateCondition(i64),
    #[error("every {0} needs a name")]
    BlankName(&'static str),
    #[error("change order {0} is numbered twice")]
    DuplicateChangeOrder(u32),
    #[error("Condition {0} would have a negative quantity")]
    NegativeQuantity(i64),
    #[error("a schedule of values line cannot be negative")]
    NegativeScheduleLine,
    #[error("there is nothing to spread on a schedule of values")]
    EmptySchedule,
    #[error("estimate file: {0}")]
    Json(String),
    #[error("export: {0}")]
    Export(String),
    #[error("item {item} has no size or style named {variant}")]
    UnknownVariant { item: String, variant: String },
    #[error("item {0} is part of its own mixture or chain")]
    MixtureLoop(String),
    #[error("mixture {0} needs a yield above zero")]
    ZeroYield(String),
    #[error("cannot swap: {0}")]
    SwapIncompatible(String),
    #[error("quote from {0} has a negative or missing price, freight or tax")]
    BadQuote(String),
    #[error("there is no supplier quote number {0}")]
    UnknownSupplier(usize),
}
