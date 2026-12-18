//! Requara's Rust server (phase 0 of the rewrite, #668). It loads the same
//! settings as the Go server, backs up an older schema, applies the same goose
//! migrations and serves the routes ported so far. Routes that are not ported
//! yet are listed in parity/routes.json and answered by the Go server.

pub mod app;
pub mod auth;
pub mod backup;
pub mod backup_s3;
pub mod backup_sftp;
pub mod bao;
pub mod config;
pub mod config_providers;
pub mod core;
pub mod db;
pub mod events;
pub mod http;
pub mod jobs;
pub mod migrate;
pub mod river;
pub mod routes;
pub mod runner;
pub mod sandbox;
pub mod seed;
pub mod serve;
pub mod services;
pub mod spec;
pub mod static_files;
pub mod storage;
pub mod testdb;
