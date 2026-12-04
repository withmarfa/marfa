use crate::{HydrateReport, SliceTier, UnregisteredType};

impl From<marfa_core::HydrateReport> for HydrateReport {
    fn from(report: marfa_core::HydrateReport) -> Self {
        HydrateReport {
            types: report.types,
            tier: report.tier.into(),
            edge_types: report.edge_types,
            items: report.items,
            edges: report.edges,
            pages: report.pages,
            pages_total: report.pages_total,
            resumed: report.resumed,
            restarted: report.restarted.map(|reason| reason.as_str().to_string()),
            in_place: report.in_place,
            cursor: report.cursor,
            registered_types: report.registered_types,
            unregistered_types: report
                .unregistered_types
                .into_iter()
                .map(|held| UnregisteredType {
                    id: held.id,
                    code: held.code,
                    message: held.message,
                })
                .collect(),
            replaced_types: report.replaced_types,
            unreplaced_types: report
                .unreplaced_types
                .into_iter()
                .map(|held| UnregisteredType {
                    id: held.id,
                    code: held.code,
                    message: held.message,
                })
                .collect(),
        }
    }
}

impl From<SliceTier> for marfa_core::SliceTier {
    fn from(tier: SliceTier) -> Self {
        match tier {
            SliceTier::Library => marfa_core::SliceTier::Library,
            SliceTier::Feed => marfa_core::SliceTier::Feed,
            SliceTier::All => marfa_core::SliceTier::All,
        }
    }
}

impl From<marfa_core::SliceTier> for SliceTier {
    fn from(tier: marfa_core::SliceTier) -> Self {
        match tier {
            marfa_core::SliceTier::Library => SliceTier::Library,
            marfa_core::SliceTier::Feed => SliceTier::Feed,
            marfa_core::SliceTier::All => SliceTier::All,
        }
    }
}
