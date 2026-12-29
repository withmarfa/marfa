pub mod app_data;
pub mod confirm;
pub mod connector;
pub mod guard;
pub mod instance;
pub mod moving;
pub mod purge;
pub mod restores;
pub mod revoke;
pub mod sign_in;
pub mod trash;
pub mod webhook;

use crate::app::refusal::Result;

pub struct Mcp {
    pub signer: confirm::Signer,
    pub restores: restores::Restores,
}

impl Mcp {
    pub fn new(auth_secret: &str) -> Result<Mcp> {
        Ok(Mcp {
            signer: confirm::Signer::derive(auth_secret)?,
            restores: restores::Restores::default(),
        })
    }
}
