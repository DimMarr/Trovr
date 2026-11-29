mod common;

use common::{insert_user, new_file, start_store};

#[tokio::test]
async fn nested_nodes_belong_to_the_owner_of_their_tree() {
    let db = start_store().await;
    let alice = insert_user(&db.pool, "alice").await;
    let bob = insert_user(&db.pool, "bob").await;
    let shared = db.store.create_folder(alice, None, "shared").await.unwrap();

    let folder = db
        .store
        .create_folder(bob, Some(shared.id), "from-bob")
        .await
        .unwrap();
    let file = db
        .store
        .create_file(new_file(bob, Some(folder.id), "a.txt", "k1"))
        .await
        .unwrap();

    for node in [&folder, &file] {
        assert_eq!(node.owner_id, alice, "{}", node.name);
        assert_eq!(node.created_by, bob, "{}", node.name);
    }
    assert_eq!(shared.created_by, alice);
}

#[tokio::test]
async fn root_nodes_belong_to_their_creator() {
    let db = start_store().await;
    let bob = insert_user(&db.pool, "bob").await;

    let folder = db.store.create_folder(bob, None, "mine").await.unwrap();
    let file = db
        .store
        .create_file(new_file(bob, None, "a.txt", "k1"))
        .await
        .unwrap();

    for node in [&folder, &file] {
        assert_eq!((node.owner_id, node.created_by), (bob, bob));
    }
}

#[tokio::test]
async fn moving_into_another_tree_hands_the_whole_subtree_over() {
    let db = start_store().await;
    let alice = insert_user(&db.pool, "alice").await;
    let bob = insert_user(&db.pool, "bob").await;
    let bobs = db.store.create_folder(bob, None, "bobs").await.unwrap();
    let moved = db.store.create_folder(alice, None, "moved").await.unwrap();
    let inner = db
        .store
        .create_file(new_file(alice, Some(moved.id), "a.txt", "k1"))
        .await
        .unwrap();

    let node = db.store.move_node(moved.id, Some(bobs.id)).await.unwrap();

    assert_eq!(node.owner_id, bob);
    assert_eq!(db.store.get_node(inner.id).await.unwrap().owner_id, bob);
    assert_eq!(
        db.store.get_node(inner.id).await.unwrap().created_by,
        alice,
        "the creator is kept"
    );
    assert!(db.store.list_root(alice).await.unwrap().is_empty());
}
