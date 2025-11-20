use crate::translation::error::Error;
use crate::translation::helpers::{self, TableSourceAndReference};
use crate::translation::mutation::check_columns;
use crate::translation::query::filtering;
use crate::translation::query::values;
use ndc_models as models;
use nonempty::NonEmpty;
use query_engine_metadata::metadata;
use query_engine_sql::sql;
use std::collections::BTreeMap;

use super::common::{get_nullable_predicate_argument, CheckArgument};

#[derive(Debug, Clone)]
pub struct UpsertMutation {
    pub collection_name: models::CollectionName,
    pub description: String,
    pub schema_name: sql::ast::SchemaName,
    pub table_name: sql::ast::TableName,
    pub by_columns: NonEmpty<metadata::database::ColumnInfo>,
    pub columns_prefix: String,
    pub objects_argument_name: models::ArgumentName,
    pub update_columns_argument_name: models::ArgumentName,
    pub pre_check: CheckArgument,
    pub post_check: CheckArgument,
    pub columns: BTreeMap<models::FieldName, metadata::database::ColumnInfo>,
    pub strategy: UpsertStrategy,
}

#[derive(Debug, Clone)]
pub enum UpsertStrategy {
    OnConflictDoUpdate,
    OnConflictDoNothing,
    Merge,
}

pub fn generate_upsert_by_unique(
    collection_name: &models::CollectionName,
    table_info: &metadata::database::TableInfo,
    mutations_prefix: Option<&String>,
) -> Vec<(models::ProcedureName, UpsertMutation)> {
    table_info
        .uniqueness_constraints
        .0
        .iter()
        .filter_map(|(db_constraint_name, keys)| {
            let (constraint_name, key_columns) =
                super::common::get_unique_constraint_name_and_key_columns(
                    "upsert",
                    collection_name,
                    db_constraint_name,
                    table_info,
                    keys,
                )?;

            let name = format!(
                "{}upsert_{collection_name}_by_{constraint_name}",
                super::common::get_version_prefix(mutations_prefix)
            );

            let description = format!(
                "Upsert any row on the '{collection_name}' collection using the {}",
                super::common::description_keys(&keys.0.values().collect())
            );

            Some((
                name.into(),
                UpsertMutation {
                    collection_name: collection_name.clone(),
                    description,
                    schema_name: sql::ast::SchemaName(table_info.schema_name.clone()),
                    table_name: sql::ast::TableName(table_info.table_name.clone()),
                    by_columns: key_columns,
                    columns_prefix: "key_".to_string(),
                    objects_argument_name: "objects".into(),
                    update_columns_argument_name: "update_columns".into(),
                    pre_check: CheckArgument {
                        argument_name: "pre_check".into(),
                        description: format!(
                            "Upsert permission pre-condition predicate over the '{collection_name}' collection"
                        ),
                    },
                    post_check: CheckArgument {
                        argument_name: "post_check".into(),
                        description: format!(
                            "Upsert permission post-condition predicate over the '{collection_name}' collection"
                        ),
                    },
                    columns: table_info.columns.clone(),
                    strategy: UpsertStrategy::OnConflictDoUpdate,
                },
            ))
        })
        .collect()
}

/// Given the description of an upsert mutation (ie, `UpsertMutation`),
/// and the arguments, output the SQL AST for an INSERT with ON CONFLICT clause.
///
/// The upsert is implemented as:
/// INSERT INTO table (columns) VALUES (values)
/// ON CONFLICT (conflict_columns) DO UPDATE SET column = EXCLUDED.column
/// WHERE pre_check
/// RETURNING *, post_check
pub fn translate(
    env: &crate::translation::helpers::Env,
    state: &mut crate::translation::helpers::State,
    mutation: &UpsertMutation,
    arguments: &BTreeMap<models::ArgumentName, serde_json::Value>,
) -> Result<(sql::ast::Insert, sql::ast::ColumnAlias), Error> {
    // Get the objects to upsert
    let objects = arguments
        .get(&mutation.objects_argument_name)
        .ok_or_else(|| Error::ArgumentNotFound(mutation.objects_argument_name.clone()))?;

    // Get the update columns specification
    let update_columns_obj = arguments
        .get(&mutation.update_columns_argument_name)
        .ok_or_else(|| Error::ArgumentNotFound(mutation.update_columns_argument_name.clone()))?;

    // Parse objects into columns and values (reuse insert logic)
    let (columns, from) = translate_objects_to_columns_and_values(env, state, mutation, objects)?;

    // Parse update columns
    let update_set = parse_update_columns(env, state, mutation, update_columns_obj)?;

    let table_name_and_reference = TableSourceAndReference {
        source: helpers::TableSource::Collection(mutation.collection_name.clone()),
        reference: sql::ast::TableReference::DBTable {
            schema: mutation.schema_name.clone(),
            table: mutation.table_name.clone(),
        },
    };

    // Build the pre_check predicate
    let pre_predicate =
        get_nullable_predicate_argument(&mutation.pre_check.argument_name, arguments)?;

    let pre_predicate_expression = filtering::translate(
        env,
        state,
        &helpers::TableScope::new(table_name_and_reference.clone()),
        &pre_predicate,
    )?;

    // Build the post_check predicate
    let post_predicate =
        get_nullable_predicate_argument(&mutation.post_check.argument_name, arguments)?;

    let post_predicate_expression = filtering::translate(
        env,
        state,
        &helpers::TableScope::new(table_name_and_reference),
        &post_predicate,
    )?;

    let check_constraint_alias =
        sql::helpers::make_column_alias(sql::helpers::CHECK_CONSTRAINT_FIELD.to_string());

    // Build conflict columns list
    let conflict_columns: Vec<sql::ast::ColumnName> = mutation
        .by_columns
        .iter()
        .map(|col| sql::ast::ColumnName(col.name.clone()))
        .collect();

    // Build the ON CONFLICT clause
    let on_conflict = Some(sql::ast::OnConflict {
        conflict_target: sql::ast::ConflictTarget::Columns(conflict_columns),
        action: sql::ast::ConflictAction::DoUpdate {
            set: update_set,
            where_: Some(sql::ast::Where(pre_predicate_expression)),
        },
    });

    // Build the INSERT statement with ON CONFLICT
    let insert = sql::ast::Insert {
        schema: mutation.schema_name.clone(),
        table: mutation.table_name.clone(),
        columns,
        from,
        on_conflict,
        returning: sql::ast::Returning(sql::ast::SelectList::SelectListComposite(
            Box::new(sql::ast::SelectList::SelectStar),
            Box::new(sql::ast::SelectList::SelectList(vec![(
                check_constraint_alias.clone(),
                post_predicate_expression,
            )])),
        )),
    };

    Ok((insert, check_constraint_alias))
}

/// Translate objects array into columns and values (similar to insert)
fn translate_objects_to_columns_and_values(
    env: &crate::translation::helpers::Env,
    state: &mut crate::translation::helpers::State,
    mutation: &UpsertMutation,
    value: &serde_json::Value,
) -> Result<(Option<Vec<sql::ast::ColumnName>>, sql::ast::InsertFrom), Error> {
    match value {
        serde_json::Value::Array(array) => {
            let mut all_columns_and_values: Vec<
                BTreeMap<sql::ast::ColumnName, sql::ast::MutationValueExpression>,
            > = vec![];

            for object in array {
                all_columns_and_values.push(translate_object_into_columns_and_values(
                    env, state, mutation, object,
                )?);
            }

            // Get union of all column names
            let union_of_columns: std::collections::BTreeSet<sql::ast::ColumnName> =
                all_columns_and_values
                    .iter()
                    .flat_map(|cols_and_vals| cols_and_vals.keys().cloned())
                    .collect();

            if union_of_columns.is_empty() {
                return Err(Error::UnexpectedStructure(
                    "Cannot upsert empty objects".to_string(),
                ));
            }

            // Add missing columns with DEFAULT
            for columns_and_values in &mut all_columns_and_values {
                for column_name in &union_of_columns {
                    if !columns_and_values.contains_key(column_name) {
                        columns_and_values.insert(
                            column_name.clone(),
                            sql::ast::MutationValueExpression::Default,
                        );
                    }
                }

                check_columns::check_columns(
                    &mutation.columns,
                    columns_and_values,
                    &mutation.collection_name,
                    &check_columns::CheckMissingColumns::Yes,
                )?;
            }

            Ok((
                Some(union_of_columns.into_iter().collect()),
                sql::ast::InsertFrom::Values(
                    all_columns_and_values
                        .into_iter()
                        .map(|columns_and_values| columns_and_values.into_values().collect())
                        .collect(),
                ),
            ))
        }
        serde_json::Value::Object(_) => Err(Error::UnexpectedStructure(format!(
            "object structure in upsert {} argument. Expecting an array of objects.",
            mutation.objects_argument_name
        ))),
        _ => Err(Error::UnexpectedStructure(format!(
            "value structure in upsert {} argument. Expecting an array of objects.",
            mutation.objects_argument_name
        ))),
    }
}

/// Translate a single upsert object into columns and values
fn translate_object_into_columns_and_values(
    env: &crate::translation::helpers::Env,
    state: &mut crate::translation::helpers::State,
    mutation: &UpsertMutation,
    object: &serde_json::Value,
) -> Result<BTreeMap<sql::ast::ColumnName, sql::ast::MutationValueExpression>, Error> {
    let mut columns_to_values = BTreeMap::new();
    match object {
        serde_json::Value::Object(object) => {
            for (name, value) in object {
                let column_info = mutation.columns.get(name.as_str()).ok_or(
                    Error::ColumnNotFoundInCollection(
                        name.clone().into(),
                        mutation.collection_name.clone(),
                    ),
                )?;

                columns_to_values.insert(
                    sql::ast::ColumnName(column_info.name.clone()),
                    sql::ast::MutationValueExpression::Expression(values::translate(
                        env,
                        state,
                        value,
                        &column_info.r#type,
                    )?),
                );
            }
            Ok(())
        }
        serde_json::Value::Array(_) => Err(Error::UnexpectedStructure(format!(
            "array of arrays structure in upsert {} argument. Expecting an array of objects.",
            mutation.objects_argument_name
        ))),
        _ => Err(Error::UnexpectedStructure(format!(
            "array of values structure in upsert {} argument. Expecting an array of objects.",
            mutation.objects_argument_name
        ))),
    }?;
    Ok(columns_to_values)
}

/// Parse update columns for the ON CONFLICT DO UPDATE clause
fn parse_update_columns(
    env: &crate::translation::helpers::Env,
    state: &mut crate::translation::helpers::State,
    mutation: &UpsertMutation,
    object: &serde_json::Value,
) -> Result<BTreeMap<sql::ast::ColumnName, sql::ast::MutationValueExpression>, Error> {
    let mut columns_to_values = BTreeMap::new();

    match object {
        serde_json::Value::Object(object) => {
            for (name, value) in object {
                let column_info = mutation.columns.get(name.as_str()).ok_or_else(|| {
                    Error::ColumnNotFoundInCollection(
                        name.clone().into(),
                        mutation.collection_name.clone(),
                    )
                })?;

                if let Some(value) =
                    parse_update_column(env, state, &name.as_str().into(), column_info, value)?
                {
                    columns_to_values.insert(sql::ast::ColumnName(column_info.name.clone()), value);
                }
            }
            Ok(())
        }
        serde_json::Value::Array(_) => Err(Error::UnexpectedStructure(format!(
            "array structure in upsert '{}' argument. Expecting an object.",
            mutation.update_columns_argument_name
        ))),
        _ => Err(Error::UnexpectedStructure(format!(
            "value structure in upsert '{}' argument. Expecting an object.",
            mutation.update_columns_argument_name
        ))),
    }?;

    Ok(columns_to_values)
}

/// Parse a single update column operation (e.g., _set)
fn parse_update_column(
    env: &crate::translation::helpers::Env,
    state: &mut crate::translation::helpers::State,
    column_name: &models::FieldName,
    column_info: &metadata::database::ColumnInfo,
    object: &serde_json::Value,
) -> Result<Option<sql::ast::MutationValueExpression>, Error> {
    match object {
        serde_json::Value::Object(object) => {
            let vec = object.into_iter().collect::<Vec<_>>();

            match vec.first() {
                None => Err(Error::UnexpectedStructure(format!(
                    "Column mapping in upsert for column '{column_name}' should contain exactly 1 operation, but got 0."
                ))),
                Some((operation, value)) => {
                    if vec.len() != 1 {
                        return Err(Error::UnexpectedStructure(format!(
                            "Column mapping in upsert for column '{column_name}' should contain exactly 1 operation, but got {}.",
                            vec.len()
                        )));
                    }
                    if *operation == "_set" {
                        Ok(Some(sql::ast::MutationValueExpression::Expression(
                            values::translate(env, state, value, &column_info.r#type)?,
                        )))
                    } else {
                        Err(Error::UnexpectedOperation {
                            column_name: column_name.clone(),
                            operation: (*operation).clone(),
                            available_operations: vec!["_set".to_string()],
                        })
                    }
                }
            }
        }
        serde_json::Value::Null => Ok(None),
        serde_json::Value::Array(_) => Err(Error::UnexpectedStructure(format!(
            "array structure in upsert column '{column_name}' argument. Expecting an object.",
        ))),
        _ => Err(Error::UnexpectedStructure(format!(
            "value structure in upsert '{column_name}' argument. Expecting an object.",
        ))),
    }
}