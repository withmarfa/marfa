mod admission;
pub mod answer;
mod attention;
mod audit;
mod auth;
mod backups;
mod blobs;
pub mod body;
mod bulk;
pub mod caller;
mod caller_address;
mod cloud;
mod compression;
mod conditional;
mod config;
mod connections;
mod connector_hosts;
mod connector_settings;
mod connector_sign_in;
mod connectors;
mod control;
mod cors;
#[cfg(test)]
mod document;
mod doors;
mod edge_types;
mod edges;
mod ends;
mod events;
mod export;
mod folders;
mod health;
mod hosts_gate;
mod housekeeping;
mod inbound;
mod item_page;
mod items;
mod jobs;
mod keys;
mod limit;
pub mod listening;
mod listing;
mod lookup;
mod mcp;
mod metrics;
mod named_instance;
mod oauth;
pub mod observe;
mod occurrences;
mod overview;
pub mod pages;
mod patience;
mod plugins;
mod profile;
mod query;
mod restore;
mod room;
mod root;
mod sources;
mod tables;
mod taken;
#[cfg(feature = "test-hooks")]
mod test_hooks;
#[cfg(test)]
pub(crate) mod test_instance;
mod transfers;
mod trash;
mod types;
mod updates;
mod vendors;
mod views;
mod webhooks;

use std::sync::Arc;

use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, Method, header};
use axum::middleware::{self, Next, from_fn, from_fn_with_state};
use axum::response::Response;
use axum::{Extension, Router};
use tower_http::catch_panic::CatchPanicLayer;

use crate::app::App;
use crate::app::refusal::{Code, Refusal};
use crate::listener::Declaration;
use admission::Admission;
use answer::{panicked, refusal_answer};
pub use connections::{Caps, Entrance, Gate};
pub use listening::serve;
use observe::{Observed, Unmatched, observe as observe_request, remember_route};
pub use patience::Patience;

use doors::{Asks, Doors, delete, get, patch, post, put};

type Routes = Doors;

async fn unmatched(method: Method, headers: HeaderMap) -> Response {
    let mut response = if method == Method::GET && headers.contains_key(conditional::REACH_HEADER) {
        refusal_answer(&Refusal::validation(
            "No operation at this path takes X-Marfa-Reach.",
        ))
    } else {
        refusal_answer(&Refusal::new(Code::NotFound, "Not found"))
    };
    response.extensions_mut().insert(Unmatched);
    response
}

fn key_doors(app: Arc<App>) -> Routes {
    Doors::new()
        .route("/keys", post(keys::mint).get(keys::list))
        .route("/keys/current", get(keys::current))
        .route("/keys/{id}", patch(keys::update).delete(keys::revoke))
        .route_layer(from_fn_with_state(app, keys::limited))
}

fn webhook_doors(app: Arc<App>) -> Routes {
    Doors::new()
        .route("/webhooks", post(webhooks::create).get(webhooks::list))
        .route(
            "/webhooks/{id}",
            get(webhooks::get)
                .patch(webhooks::update)
                .delete(webhooks::delete),
        )
        .route("/webhooks/{id}/secret", post(webhooks::replace_secret))
        .route("/webhooks/{id}/deliveries", get(webhooks::deliveries))
        .route(
            "/webhooks/{id}/deliveries/{delivery_id}/redeliver",
            post(webhooks::redeliver),
        )
        .route("/items/bulk-actions/jobs/{id}", get(jobs::read))
        .route("/items/bulk-actions/jobs/{id}/cancel", post(jobs::cancel))
        .admitting(app, Admission::Presented)
}

fn transfer_doors() -> Routes {
    Doors::new()
        .route("/transfers", post(transfers::start).get(transfers::open))
        .route("/transfers/{id}", get(transfers::read))
        .route("/transfers/{id}/file", get(transfers::file))
        .route("/transfers/{id}/confirm", post(transfers::confirm))
        .route("/transfers/{id}/cancel", post(transfers::cancel))
}

fn schema_doors() -> Routes {
    Doors::new()
        .route("/plugins", get(plugins::list).post(plugins::install))
        .route(
            "/plugins/{name}",
            get(plugins::read).delete(plugins::remove),
        )
        .route(
            "/plugins/{name}/connector/mapping",
            get(plugins::mapping).put(plugins::save_mapping),
        )
        .route(
            "/plugins/{name}/connector/mapping/rewrite",
            post(plugins::rewrite),
        )
        .route(
            "/plugins/{name}/connector/mapping/rewrite/done",
            post(plugins::rewrite_done),
        )
        .route("/types", get(types::list).post(types::register))
        .route("/types/normalize", post(types::normalize))
        .route(
            "/types/{id}",
            get(types::read).put(types::replace).delete(types::delete),
        )
        .route(
            "/types/{id}/icon",
            put(types::set_icon).delete(types::clear_icon),
        )
        .route(
            "/edge-types",
            get(edge_types::list).post(edge_types::register),
        )
        .route("/edge-types/{id}", delete(edge_types::delete))
}

fn connector_host_doors() -> Routes {
    Doors::new()
        .route(
            "/connector-hosts",
            post(connector_hosts::create).get(connector_hosts::list),
        )
        .route(
            "/connector-hosts/{id}",
            get(connector_hosts::read).delete(connector_hosts::remove),
        )
        .route("/connector-hosts/{id}/link", post(connector_hosts::link))
        .route(
            "/plugins/{name}/connector",
            get(plugins::control).put(connector_hosts::assign),
        )
        .route("/plugins/{name}/connector/pause", post(plugins::pause))
        .route("/plugins/{name}/connector/resume", post(plugins::resume))
        .route("/plugins/{name}/connector/run", post(plugins::run))
        .route(
            "/plugins/{name}/connector/interval",
            put(plugins::set_interval).delete(plugins::clear_interval),
        )
        .route(
            "/plugins/{name}/connector/previews",
            post(plugins::request_preview).get(plugins::previews),
        )
        .route(
            "/plugins/{name}/connector/previews/{id}",
            get(plugins::preview).post(plugins::answer_preview),
        )
        .route(
            "/plugins/{name}/connector/settings",
            get(connector_settings::list).patch(connector_settings::set),
        )
        .route(
            "/plugins/{name}/connector/sign-in",
            post(connector_sign_in::start).get(connector_sign_in::status),
        )
        .route("/connector-hosts/self", get(connector_hosts::own))
        .route(
            "/connector-hosts/self/connectors/{plugin}/sandbox",
            put(connector_hosts::report_sandbox),
        )
        .asking_at(
            Method::PUT,
            "/connector-hosts/self/connectors/{plugin}/sandbox",
            Asks::Host,
        )
        .route(
            "/connector-hosts/self/connectors/{plugin}/key",
            post(connector_hosts::mint),
        )
        .asking_at(Method::GET, "/connector-hosts/self", Asks::Host)
        .asking_at(
            Method::POST,
            "/connector-hosts/self/connectors/{plugin}/key",
            Asks::Host,
        )
        .route("/connector-hosts/redeem", post(connector_hosts::redeem))
        .asking_at(Method::POST, "/connector-hosts/redeem", Asks::Nothing)
        .route_layer(from_fn(no_store))
}

/// The one door that answers a connector's secrets, to its own key.
fn connector_setting_doors(app: Arc<App>) -> Routes {
    Doors::new()
        .route("/connectors/{id}/settings", get(connector_settings::own))
        .route(
            "/connectors/{id}/access-token",
            post(connector_settings::access_token),
        )
        .route_layer(from_fn(no_store))
        .admitting(app, Admission::Presented)
}

fn type_move_doors(app: Arc<App>) -> Routes {
    Doors::new()
        .route("/types/{id}/move", post(jobs::move_type))
        .admitting(app, Admission::Mapped)
}

fn overview_doors(app: Arc<App>) -> Routes {
    Doors::new()
        .route("/overview", get(overview::read))
        .admitting(app, Admission::Mapped)
}

fn attention_doors(app: Arc<App>) -> Routes {
    Doors::new()
        .route("/attention", get(attention::list))
        .admitting(app, Admission::Presented)
}

fn count_doors(app: Arc<App>) -> Routes {
    Doors::new()
        .route("/items/stats", get(listing::stats))
        .route("/export", get(export::export))
        .admitting(app, Admission::Mapped)
}

fn item_doors(app: Arc<App>) -> Routes {
    Doors::new()
        .route("/items", post(items::create).get(listing::items))
        .route("/search", get(listing::search))
        .route("/events", get(events::open))
        .route("/occurrences", get(occurrences::list))
        .route("/views", post(views::create))
        .route("/views/{id}", patch(views::update).delete(views::delete))
        .route("/views/{id}/items", get(views::items))
        .route("/views/{id}/groups", get(views::groups))
        .route("/items/bulk", post(bulk::write))
        .route("/items/bulk-actions", post(jobs::queue))
        .route("/items/bulk-get", post(items::bulk_get))
        .route("/items/counts", post(items::counts))
        .route("/items/titles", post(items::titles))
        .route("/items/blobs", post(items::holders))
        .route("/items/addresses", post(items::addresses))
        .route("/items/lookup", post(lookup::lookup))
        .route("/items/tombstones", post(lookup::settle))
        .route("/items/trash", post(trash::trash))
        .route("/items/trash-named", post(trash::trash_named))
        .route("/items/trash-preview", post(trash::preview))
        .route("/items/{id}", get(items::read).patch(items::update))
        .route("/items/{id}/transition", post(trash::transition))
        .route("/items/{id}/versions", get(items::versions))
        .route("/items/{id}/tables", get(tables::list))
        .route(
            "/items/{id}/tables/{table}/rows",
            get(tables::rows).post(tables::write),
        )
        .route("/items/{id}/tables/{table}/rows/{row}", get(tables::row))
        .route("/items/{id}/tables/{table}/totals", get(tables::totals))
        .route("/items/{id}/tables/{table}/groups", post(tables::groups))
        .route("/items/{id}/tables/{table}/batches", get(tables::batches))
        .route(
            "/items/{id}/tables/{table}/batches/{batch}/undo",
            post(tables::undo),
        )
        .route("/items/{id}/edges", get(edges::outbound))
        .route("/items/{id}/backrefs", get(edges::backrefs))
        .route(
            "/items/{id}/tags",
            post(items::add_tags).put(items::set_tags),
        )
        .route("/items/{id}/tags/{tag}", delete(items::remove_tag))
        .route("/items/{id}/extensions", get(items::extensions))
        .route(
            "/items/{id}/extensions/{namespace}",
            get(items::extension)
                .put(items::set_extension)
                .delete(items::clear_extension),
        )
        .route("/tags", get(items::tags))
        .route("/edges", post(edges::create).get(edges::list))
        .route("/edges/bulk", post(edges::write_page))
        .route(
            "/edges/{id}",
            get(edges::read).patch(edges::update).delete(edges::delete),
        )
        .admitting(app, Admission::Mapped)
}

fn folder_setting_doors(app: Arc<App>) -> Routes {
    Doors::new()
        .route("/folders", post(folders::create))
        .route("/folders/{id}", patch(folders::update))
        .route("/folders/{id}/revoke", post(folders::revoke))
        .admitting(app, Admission::Mapped)
}

fn folder_status_doors(app: Arc<App>) -> Routes {
    Doors::new()
        .route("/folders", get(folders::inventory))
        .route(
            "/folders/{id}/status",
            put(folders::report).get(folders::status),
        )
        .route("/folders/{id}/status/{copy}", delete(folders::withdraw))
        .route("/folders/{id}/directories", get(folders::directories))
        .admitting(app, Admission::Presented)
}

fn blob_doors() -> Routes {
    Doors::new()
        .route("/restore", post(restore::restore))
        .route("/blobs", post(blobs::upload))
        .route("/blobs/fetch", post(blobs::upload_from_address))
        .route("/blobs/stores", get(blobs::stores))
        .route("/blobs/orphans", get(blobs::orphans))
        .route("/blobs/{hash}", get(blobs::download).head(blobs::head))
        .route("/blobs/{hash}/url", get(blobs::url))
        .route("/blobs/{hash}/copies", get(blobs::copies))
        .route("/blobs/{hash}/copies/{store}", delete(blobs::drop_copy))
        .route(
            "/blobs/{hash}/fetch",
            get(blobs::fetch).head(blobs::fetch_head),
        )
        .asking_at(Method::GET, "/blobs/{hash}/fetch", Asks::Nothing)
        .asking_at(Method::HEAD, "/blobs/{hash}/fetch", Asks::Nothing)
}

fn owner_item_doors() -> Routes {
    Doors::new()
        .route("/items/summaries", get(trash::summaries))
        .route("/items/{id}", delete(trash::delete))
        .route("/items/{id}/restore", post(trash::restore))
        .route("/items/{id}/purge", post(trash::purge))
        .route("/trash", get(trash::bin))
        .route("/trash/empty", post(trash::empty))
}

/// The owner's browser moves a vendor too, as only the owner may.
fn vendor_doors() -> Routes {
    Doors::new()
        .route("/app-vendors", get(vendors::list))
        .route("/app-vendors/{vendor}", put(vendors::give))
        .route(
            "/app-vendors/{vendor}/data",
            get(vendors::data).delete(vendors::remove_data),
        )
        .asking(Asks::Session)
        .route_layer(from_fn(no_store))
}

fn profile_doors() -> Routes {
    Doors::new()
        .route("/profile", get(profile::read_own).patch(profile::update))
        .route(
            "/profile/avatar",
            get(profile::read).put(profile::put_profile),
        )
}

fn config_doors() -> Routes {
    Doors::new()
        .route(
            "/config",
            get(config::read).put(config::put).patch(config::patch),
        )
        .route("/config/address-check", post(config::address_check))
        .route("/config/settings", get(config::settings))
        .route(
            "/cloud/link",
            get(cloud::read).post(cloud::start).delete(cloud::unlink),
        )
}

fn connector_doors(app: Arc<App>) -> Routes {
    Doors::new()
        .route(
            "/connectors",
            post(connectors::register).get(connectors::list),
        )
        .route(
            "/connectors/{id}",
            get(connectors::read).delete(connectors::remove),
        )
        .route("/connectors/kept", get(connectors::list_kept))
        .route("/connectors/kept/{source}", delete(connectors::clear_kept))
        .route("/connectors/{id}/heartbeat", post(connectors::heartbeat))
        .route(
            "/connectors/{id}/runs",
            post(connectors::report_run).get(connectors::runs),
        )
        .route(
            "/connectors/{id}/hold",
            post(connectors::take_hold).delete(connectors::release_hold),
        )
        .route(
            "/connectors/{id}/state",
            get(connectors::state)
                .put(connectors::replace_state)
                .delete(connectors::clear_state),
        )
        .route(
            "/connectors/{id}/agreements",
            post(connectors::write_agreements).get(connectors::list_agreements),
        )
        .route(
            "/connectors/{id}/agreements/lookup",
            post(connectors::lookup_agreements),
        )
        .route(
            "/connectors/{id}/agreements/purged",
            get(connectors::list_purged_links),
        )
        .route(
            "/connectors/{id}/endpoints",
            post(inbound::create_endpoint).get(inbound::list_endpoints),
        )
        .route(
            "/connectors/{id}/endpoints/{endpoint_id}",
            delete(inbound::retire_endpoint),
        )
        .route("/connectors/{id}/deliveries", get(inbound::list_deliveries))
        .route(
            "/connectors/{id}/deliveries/handled",
            post(inbound::mark_handled),
        )
        .route(
            "/connectors/{id}/deliveries/{delivery_id}/body",
            get(inbound::delivery_body),
        )
        .admitting(app, Admission::Presented)
}

fn shared(app: Arc<App>) -> Routes {
    Doors::new()
        .route("/", get(root::describe))
        .route("/health", get(health::answer))
        .route("/openapi.json", get(root::document))
        .asking(Asks::Nothing)
        .route("/audit", get(audit::list))
        .route("/housekeeping", get(housekeeping::list))
        .route("/metrics", get(metrics::read))
        .route("/housekeeping/{name}/run", post(housekeeping::run))
        .route("/clock/confirm", post(housekeeping::confirm_clock))
        .route("/update", get(updates::read).post(updates::start))
        .route("/backups", get(backups::list).post(backups::run))
        .route("/backups/folder/adopt", post(backups::adopt_folder))
        .route(
            "/backups/{instance_id}/{name}/restore",
            post(backups::restore),
        )
        .route("/sources", get(sources::list))
        .route(
            "/sources/{source}",
            get(sources::read).patch(sources::update),
        )
        .merge(schema_doors())
        .merge(connector_host_doors())
        .merge(type_move_doors(app.clone()))
        .merge(key_doors(app.clone()))
        .merge(webhook_doors(app.clone()))
        .merge(item_doors(app.clone()))
        .merge(folder_setting_doors(app.clone()))
        .merge(folder_status_doors(app.clone()))
        .merge(blob_doors())
        .merge(connector_doors(app.clone()))
        .merge(connector_setting_doors(app.clone()))
        .merge(overview_doors(app.clone()))
        .merge(attention_doors(app.clone()))
        .merge(count_doors(app))
        .merge(owner_item_doors())
        .merge(vendor_doors())
        .merge(transfer_doors())
        .merge(auth::owner_doors())
        .merge(profile_doors())
        .merge(config_doors())
}

fn finished(routes: Routes, app: Arc<App>, listener: Declaration) -> Router {
    let credentials = Arc::new(routes.credentials());
    let gate = hosts_gate::Gate {
        app: app.clone(),
        credentials: credentials.clone(),
    };
    let checking = body::Checking {
        app: app.clone(),
        credentials,
    };
    let judging = named_instance::Judging {
        app: app.clone(),
        writes: Arc::new(routes.judged_writes()),
    };
    let observed = Observed {
        app: app.clone(),
        listener: Arc::new(listener),
    };
    let router = routes
        .into_router()
        .method_not_allowed_fallback(unmatched)
        .route_layer(from_fn_with_state(app.clone(), room::answered))
        .route_layer(from_fn_with_state(checking, body::checked))
        .route_layer(from_fn_with_state(gate, hosts_gate::kept))
        .route_layer(from_fn_with_state(app.clone(), conditional::judged))
        .route_layer(from_fn_with_state(judging, named_instance::judged))
        .route_layer(from_fn_with_state(app.clone(), limit::requests))
        .route_layer(from_fn(remember_route))
        .fallback(unmatched)
        .layer(CatchPanicLayer::custom(panicked))
        .layer(from_fn_with_state(observed, observe_request))
        .with_state(app);
    compression::gzip_json(router)
}

/// The server's own API for what it runs for a caller, such as a transfer's writes.
pub fn internal(app: Arc<App>) -> Router {
    let routes = shared(app.clone());
    finished(routes, app, Declaration::internal())
}

/// What a transfer's runner sends its requests through.
pub fn transfer_door(app: Arc<App>) -> Arc<dyn crate::app::transfers::Door> {
    Arc::new(transfers::Internal(internal(app)))
}

pub fn public(app: Arc<App>) -> Router {
    let listener = app.settings.start.public_listener.clone();
    public_on(app, listener)
}

/// Where a provider sends the owner's browser back from a connector's sign-in; the state is the credential.
fn sign_in_return_doors() -> Routes {
    Doors::new()
        .route("/connect/oauth/callback", get(connector_sign_in::callback))
        .asking(Asks::Nothing)
        .unjudged()
}

/// A sender's address is its credential and the sender holds no copy of the instance.
fn sender_doors() -> Routes {
    Doors::new()
        .route("/inbound/{token}", post(inbound::receive))
        .unjudged()
}

/// Any text after `/i/` reaches the page, which tells a well-formed id from the rest.
fn item_page_doors() -> Routes {
    Doors::new()
        .route("/i/", get(item_page::open))
        .route("/i/{*id}", get(item_page::open))
        .asking(Asks::Nothing)
        .unjudged()
}

/// Sign-in and OAuth callers hold no copy of the instance.
fn public_doors(app: Arc<App>) -> Routes {
    shared(app)
        .merge(oauth::grant_doors())
        .merge(auth::doors().unjudged())
        .merge(oauth::doors().unjudged())
        .merge(mcp::doors())
        .merge(item_page_doors())
        .merge(sender_doors())
        .merge(sign_in_return_doors())
}

pub fn public_on(app: Arc<App>, listener: Declaration) -> Router {
    let tuning = &app.settings.start.tuning;
    let (deadline, wait) = (tuning.body_deadline, room::CanWait(tuning.room_wait));
    let routes = public_doors(app.clone());
    let pages = cors::Pages {
        app: app.clone(),
        served: Arc::new(cors::Served::of(&routes)),
    };
    finished(routes, app.clone(), listener)
        .layer(Extension(wait))
        .layer(from_fn_with_state(deadline, body::due_within))
        .layer(from_fn_with_state(pages, cors::pages))
}

pub(crate) async fn no_store(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn control_doors(app: &Arc<App>) -> Routes {
    let routes = shared(app.clone())
        .merge(oauth::grant_doors())
        .route("/_control/setup/status", get(control::setup_status))
        .route("/_control/setup/claim", post(control::setup_claim))
        .route("/_control/setup/code", post(control::setup_code))
        .route("/_control/setup/ticket", post(control::setup_ticket))
        .route("/_control/owner/recover", post(control::recover_owner));
    #[cfg(feature = "test-hooks")]
    let routes = if app.settings.start.test_hooks {
        routes
            .route(
                "/_control/test/clock",
                get(test_hooks::read_clock).post(test_hooks::move_clock),
            )
            .route(
                "/_control/test/faults",
                get(test_hooks::read_faults)
                    .put(test_hooks::set_fault)
                    .delete(test_hooks::clear_faults),
            )
            .route("/_control/test/database", get(test_hooks::read_database))
            .route(
                "/_control/test/blob-stores",
                get(test_hooks::inspect_stores),
            )
    } else {
        routes
    };
    routes
}

pub fn control(app: Arc<App>) -> Router {
    let wait = room::CanWait(app.settings.start.tuning.room_wait);
    finished(control_doors(&app), app, Declaration::control())
        .layer(Extension(wait))
        .layer(middleware::from_fn(no_store))
        .layer(from_fn_with_state(
            body::CONTROL_BODY_DEADLINE,
            body::due_within,
        ))
}
