//! What a `where_has` closure may name of the enclosing rows, and what it
//! still refuses.

use crate::fixtures::memory_database;
use tideorm::prelude::*;

#[tideorm::model(table = "outer_nodes")]
struct Node {
    #[tideorm(primary_key)]
    id: i64,
    parent_id: Option<i64>,
    rank: i64,
}

#[tideorm::model(table = "outer_marks")]
struct Mark {
    #[tideorm(primary_key)]
    id: i64,
    node_id: i64,
    score: i64,
}

#[tokio::test]
async fn a_table_name_means_the_nearest_of_its_rows() {
    let db = memory_database(
        "CREATE TABLE outer_nodes(id INTEGER PRIMARY KEY, parent_id INTEGER, rank INTEGER NOT NULL);
         INSERT INTO outer_nodes VALUES(1,NULL,100),(2,1,0);
         CREATE TABLE outer_marks(id INTEGER PRIMARY KEY, node_id INTEGER NOT NULL, score INTEGER NOT NULL);
         INSERT INTO outer_marks VALUES(1,2,5)",
    )
    .await;

    // The child's rank is 0 and its parent's 100: only the child's lets 5 pass.
    let parents = Node::query_with(&db)
        .where_has("parent_id", "id", |children: QueryBuilder<Node>| {
            children.where_has::<Mark>(Mark::NODE_ID, Node::ID, |marks| {
                marks.where_column_gt(Mark::SCORE, Node::RANK)
            })
        })
        .pluck(Node::ID)
        .await
        .unwrap();
    assert_eq!(parents, [1]);
}

#[test]
fn names_the_closure_cannot_reach_are_refused() {
    let refused = |constrain: fn(QueryBuilder<Mark>) -> QueryBuilder<Mark>| {
        Node::query()
            .where_has(Mark::NODE_ID, Node::ID, constrain)
            .validate()
            .unwrap_err()
            .to_string()
    };

    let misspelt = refused(|marks| marks.where_eq("outer_nodes.rnak", 1));
    assert!(
        misspelt.contains("unknown WHERE column 'outer_nodes.rnak' for model 'outer_nodes'"),
        "{misspelt}"
    );
    let compared = refused(|marks| marks.where_column_gt("score", "outer_nodes.rnak"));
    assert!(compared.contains("'outer_nodes.rnak'"), "{compared}");
    let unknown = refused(|marks| marks.where_eq("elsewhere.rank", 1));
    assert!(unknown.contains("qualifier 'elsewhere'"), "{unknown}");
    let ordered = refused(|marks| marks.order_by("outer_nodes.rank", Order::Asc));
    assert!(
        ordered.contains("ORDER BY column qualifier 'outer_nodes'"),
        "{ordered}"
    );
}

#[cfg(feature = "encrypted-fields")]
#[test]
fn an_encrypted_outer_column_is_not_compared() {
    use crate::fixtures::encrypted_error;

    #[tideorm::model(table = "outer_vaults", encrypted = "secret")]
    struct Vault {
        #[tideorm(primary_key)]
        id: i64,
        secret: String,
    }

    let constraints: [fn(QueryBuilder<Mark>) -> QueryBuilder<Mark>; 3] = [
        |marks| marks.where_eq(Vault::SECRET, "x"),
        |marks| marks.where_column_eq(Mark::SCORE, Vault::SECRET),
        |marks| marks.where_column_eq(Vault::SECRET, Mark::SCORE),
    ];
    for constrain in constraints {
        encrypted_error(
            Vault::query()
                .where_has(Mark::NODE_ID, Vault::ID, constrain)
                .validate(),
        );
    }
    encrypted_error(
        Vault::query()
            .where_column_eq("id", Vault::SECRET)
            .validate(),
    );
}
