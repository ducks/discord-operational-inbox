pub mod auth;
pub mod config;
pub mod conversation;
pub mod demo;
pub mod domain;
pub mod llm;
pub mod normalization;
pub mod notifications;
pub mod platform;
pub mod reconciliation;
pub mod scheduler;
pub mod secrets;
pub mod storage;
pub mod web;
pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

pub mod item_edits;

pub mod audit_trail;

pub mod processing_health;

pub mod digest;
