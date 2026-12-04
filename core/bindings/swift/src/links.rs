use crate::{BodyLinks, BodyName, BodyTarget, LinkCandidates, LinkPart, LinkParts, LinkState};

impl From<marfa_core::BodyLinks> for BodyLinks {
    fn from(links: marfa_core::BodyLinks) -> BodyLinks {
        BodyLinks {
            links: links.links.into_iter().map(Into::into).collect(),
            embeds: links.embeds.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<marfa_core::BodyName> for BodyName {
    fn from(name: marfa_core::BodyName) -> BodyName {
        BodyName {
            text: name.text,
            name: name.name,
            target: match name.target {
                marfa_core::BodyTarget::Item { id } => BodyTarget::Item { id },
                marfa_core::BodyTarget::Pending => BodyTarget::Pending,
                marfa_core::BodyTarget::Missing => BodyTarget::Missing,
                marfa_core::BodyTarget::Ambiguous => BodyTarget::Ambiguous,
                marfa_core::BodyTarget::Refused { reason } => BodyTarget::Refused { reason },
            },
        }
    }
}

impl From<marfa_core::LinkPart> for LinkPart {
    fn from(part: marfa_core::LinkPart) -> LinkPart {
        LinkPart {
            text: part.text,
            start: part.start,
            end: part.end,
        }
    }
}

impl From<marfa_core::LinkParts> for LinkParts {
    fn from(link: marfa_core::LinkParts) -> LinkParts {
        LinkParts {
            text: link.text,
            start: link.start,
            end: link.end,
            target: link.target,
            name: link.name.into(),
            heading: link.heading.map(Into::into),
            row: link.row.map(Into::into),
            alias: link.alias.map(Into::into),
        }
    }
}

impl From<marfa_core::LinkCandidates> for LinkCandidates {
    fn from(link: marfa_core::LinkCandidates) -> LinkCandidates {
        LinkCandidates {
            target: link.target,
            state: match link.state {
                marfa_core::LinkState::Bound => LinkState::Bound,
                marfa_core::LinkState::Ambiguous => LinkState::Ambiguous,
                marfa_core::LinkState::Unresolved => LinkState::Unresolved,
            },
            item: link.item,
            candidates: link.candidates,
        }
    }
}
