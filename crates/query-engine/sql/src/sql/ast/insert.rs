#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnConflict {
    pub conflict_target: ConflictTarget,
    pub action: ConflictAction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConflictTarget {
    Columns(Vec<ColumnName>),
    Constraint(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConflictAction {
    DoNothing,
    DoUpdate {
        set_clauses: Vec<SetClause>,
        where_clause: Option<Expression>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Insert {
    pub table: TableReference,
    pub columns: Vec<ColumnName>,
    pub values: Values,
    pub on_conflict: Option<OnConflict>, // New field
    pub returning: Option<Returning>,
}