//! depwalk builds a dependency graph from sources a project already has and answers
//! questions about it from memory.
//!
//! The crate is split so that the query code never knows where a graph came from:
//! - [`graph`] holds the snapshot format and the in-memory graph;
//! - [`query`] answers questions on an in-memory graph;
//! - [`config`], [`reader`] and [`jira`] turn a project's sources into a snapshot;
//! - [`render`] prints answers as text or JSON;
//! - [`find`] searches the documents as they are on disk, without a graph.
//!
//! A long-running server can later hold a [`graph::Graph`] and call [`query`] directly.

pub mod code;
pub mod columns;
pub mod config;
pub mod find;
pub mod graph;
pub mod jira;
pub mod query;
pub mod reader;
pub mod render;
pub mod typescript;
