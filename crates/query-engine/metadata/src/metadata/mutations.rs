//! Generated mutations-related metadata information.

use std::collections::BTreeMap;

use crate::metadata;
use ndc_models as models;

/// Which version of the generated mutations will be included in the schema
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum MutationsVersion {
    V1,
    V2,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpsertStrategy {
    OnConflictDoUpdate,
    OnConflictDoNothing,
    Merge,
}

#[derive(Debug, Clone)]
pub struct UpsertMutation {
    pub collection_name: models::CollectionName,
    pub description: String,
    pub schema_name: String,
    pub table_name: String,
    pub conflict_columns: Vec<models::FieldName>,
    pub strategy: UpsertStrategy,
    pub update_columns: BTreeMap<models::FieldName, metadata::database::ColumnInfo>,
}
