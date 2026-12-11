use super::*;

async fn test_pool() -> SqlitePool {
    // インメモリ DB は接続ごとに別データベースになるため、プールは1接続に固定する
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    run_migrations(&pool).await.unwrap();
    pool
}

async fn add_result(
    pool: &SqlitePool,
    user_id: u64,
    pokemon_id: i16,
    is_correct: bool,
    attempts: u32,
    answered_at: i64,
) {
    insert_dareda_result(pool, user_id, pokemon_id, is_correct, attempts, answered_at)
        .await
        .unwrap();
}

#[tokio::test]
async fn migrations_create_tables() {
    let pool = test_pool().await;
    insert_verify_log(&pool, 1, "success", 100).await.unwrap();
    insert_member_join(&pool, 1, 100, 50).await.unwrap();
    add_result(&pool, 1, 25, true, 1, 100).await;
}

#[tokio::test]
async fn verify_log_rejects_invalid_result() {
    let pool = test_pool().await;
    let result = insert_verify_log(&pool, 1, "unknown", 100).await;
    assert!(result.is_err());
}

#[tokio::test]
async fn ranking_orders_by_correct_count() {
    let pool = test_pool().await;
    for i in 0..3 {
        add_result(&pool, 1, 1, true, 1, 100 + i).await;
    }
    add_result(&pool, 2, 1, true, 1, 100).await;

    let rows = dareda_ranking(&pool, Period::All, 1000, 10).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].user_id, 1);
    assert_eq!(rows[0].correct_count, 3);
    assert_eq!(rows[1].user_id, 2);
}

#[tokio::test]
async fn ranking_tiebreaks_by_avg_attempts() {
    let pool = test_pool().await;
    // 正解数同数（1）。平均試行回数が少ない user 2 が上位
    add_result(&pool, 1, 1, true, 3, 100).await;
    add_result(&pool, 2, 1, true, 1, 200).await;

    let rows = dareda_ranking(&pool, Period::All, 1000, 10).await.unwrap();
    assert_eq!(rows[0].user_id, 2);
    assert_eq!(rows[1].user_id, 1);
}

#[tokio::test]
async fn ranking_tiebreaks_by_first_reached() {
    let pool = test_pool().await;
    // 正解数同数（1）・平均試行回数同数（1.0）の3人。先に到達した順に user 2, 1, 3
    add_result(&pool, 1, 1, true, 1, 200).await;
    add_result(&pool, 2, 1, true, 1, 100).await;
    add_result(&pool, 3, 1, true, 1, 300).await;

    let rows = dareda_ranking(&pool, Period::All, 1000, 10).await.unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].user_id, 2);
    assert_eq!(rows[1].user_id, 1);
    assert_eq!(rows[2].user_id, 3);
}

#[tokio::test]
async fn ranking_week_boundary() {
    let pool = test_pool().await;
    let now = 1_000_000;
    let cutoff = now - 7 * 24 * 60 * 60;
    add_result(&pool, 1, 1, true, 1, cutoff - 1).await; // 範囲外
    add_result(&pool, 2, 1, true, 1, cutoff).await; // 境界（含む）
    add_result(&pool, 3, 1, true, 1, cutoff + 1).await; // 範囲内

    let rows = dareda_ranking(&pool, Period::Week, now, 10).await.unwrap();
    let ids: Vec<i64> = rows.iter().map(|r| r.user_id).collect();
    assert_eq!(ids, vec![2, 3]);
}

#[tokio::test]
async fn ranking_month_boundary() {
    let pool = test_pool().await;
    let now = 10_000_000;
    let cutoff = now - 30 * 24 * 60 * 60;
    add_result(&pool, 1, 1, true, 1, cutoff - 1).await;
    add_result(&pool, 2, 1, true, 1, cutoff).await;

    let rows = dareda_ranking(&pool, Period::Month, now, 10).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].user_id, 2);
}

#[tokio::test]
async fn ranking_all_includes_old_entries() {
    let pool = test_pool().await;
    add_result(&pool, 1, 1, true, 1, 1).await;

    let rows = dareda_ranking(&pool, Period::All, 10_000_000, 10)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
}

#[tokio::test]
async fn ranking_empty_when_no_correct_answers() {
    let pool = test_pool().await;
    add_result(&pool, 1, 1, false, 3, 100).await;

    let rows = dareda_ranking(&pool, Period::All, 1000, 10).await.unwrap();
    assert!(rows.is_empty());
}

#[tokio::test]
async fn ranking_limits_to_top_10() {
    let pool = test_pool().await;
    for user in 1..=12 {
        add_result(&pool, user, 1, true, 1, 100 + user as i64).await;
    }

    let rows = dareda_ranking(&pool, Period::All, 1000, 10).await.unwrap();
    assert_eq!(rows.len(), 10);
}

#[tokio::test]
async fn stats_computes_aggregate_fields() {
    let pool = test_pool().await;
    add_result(&pool, 1, 25, true, 2, 100).await;
    add_result(&pool, 1, 26, true, 4, 200).await;
    add_result(&pool, 1, 27, false, 3, 300).await;

    let stats = dareda_stats(&pool, 1).await.unwrap();
    assert_eq!(stats.correct_count, 2);
    assert_eq!(stats.total_count, 3);
    assert_eq!(stats.avg_attempts, Some(3.0));
}

#[tokio::test]
async fn stats_returns_zero_for_unknown_user() {
    let pool = test_pool().await;
    let stats = dareda_stats(&pool, 999).await.unwrap();
    assert_eq!(stats.correct_count, 0);
    assert_eq!(stats.total_count, 0);
    assert_eq!(stats.avg_attempts, None);
    assert!(stats.recent.is_empty());
}

#[tokio::test]
async fn stats_recent_returns_10_newest_first() {
    let pool = test_pool().await;
    for i in 0..12 {
        add_result(&pool, 1, i as i16, true, 1, 100 + i as i64).await;
    }

    let stats = dareda_stats(&pool, 1).await.unwrap();
    assert_eq!(stats.recent.len(), 10);
    assert_eq!(stats.recent[0].pokemon_id, 11);
    assert_eq!(stats.recent[9].pokemon_id, 2);
}

#[tokio::test]
async fn ranking_avg_attempts_uses_correct_answers_only() {
    let pool = test_pool().await;
    // 正解数は2人とも1。user 1 は正解1回（1回で正解）＋別ゲームの不正解（5回）、
    // user 2 は正解1回（2回で正解）のみ。
    // 正解のみの平均: user 1 = 1.0 < user 2 = 2.0 なので user 1 が上位。
    // 全レコードの平均だと user 1 = 3.0 > user 2 = 2.0 となり順位が逆転する。
    add_result(&pool, 1, 1, true, 1, 100).await;
    add_result(&pool, 1, 2, false, 5, 200).await;
    add_result(&pool, 2, 1, true, 2, 300).await;

    let rows = dareda_ranking(&pool, Period::All, 1000, 10).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].user_id, 1);
    assert_eq!(rows[0].avg_attempts, 1.0);
    assert_eq!(rows[1].user_id, 2);
}

#[tokio::test]
async fn concurrent_writes_do_not_fail() {
    // busy_timeout 設定込みの connect() を使い、複数接続からの同時書き込みが
    // SQLITE_BUSY で失敗しないことを確認する
    let path = std::env::temp_dir().join(format!(
        "ayanamist-test-{}-{}.db",
        std::process::id(),
        now_unix()
    ));
    let path_str = path.to_string_lossy().into_owned();

    let pool = connect(&path_str).await.unwrap();
    let mut handles = Vec::new();
    for i in 0..20u64 {
        let pool = pool.clone();
        handles.push(tokio::spawn(async move {
            insert_dareda_result(&pool, i, 1, true, 1, 100).await
        }));
    }
    for handle in handles {
        handle.await.unwrap().unwrap();
    }

    let stats = dareda_stats(&pool, 7).await.unwrap();
    assert_eq!(stats.total_count, 1);

    pool.close().await;
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{path_str}{suffix}"));
    }
}

#[tokio::test]
async fn mod_case_roundtrip_and_filters() {
    let pool = test_pool().await;
    let id1 = insert_mod_case(&pool, 1, 10, 99, "warn", Some("spam"), 2, 100)
        .await
        .unwrap();
    let id2 = insert_mod_case(&pool, 1, 10, 99, "timeout", None, 0, 200)
        .await
        .unwrap();
    insert_mod_case(&pool, 1, 20, 99, "warn", None, 1, 300)
        .await
        .unwrap();

    let case = get_mod_case(&pool, id1).await.unwrap().unwrap();
    assert_eq!(case.action, "warn");
    assert_eq!(case.reason.as_deref(), Some("spam"));
    assert_eq!(case.points, 2);
    assert!(case.active);

    // 新しい順・ユーザー絞り込み
    let cases = list_mod_cases(&pool, 1, Some(10), None, 10, 0)
        .await
        .unwrap();
    assert_eq!(cases.len(), 2);
    assert_eq!(cases[0].id, id2);

    // アクション絞り込み
    let warns = list_mod_cases(&pool, 1, None, Some("warn"), 10, 0)
        .await
        .unwrap();
    assert_eq!(warns.len(), 2);

    // 理由の書き換えと有効/無効
    assert!(
        update_mod_case_reason(&pool, id1, Some("edited"))
            .await
            .unwrap()
    );
    assert_eq!(
        get_mod_case(&pool, id1)
            .await
            .unwrap()
            .unwrap()
            .reason
            .as_deref(),
        Some("edited")
    );
    assert!(set_mod_case_active(&pool, id1, false).await.unwrap());
    assert!(!get_mod_case(&pool, id1).await.unwrap().unwrap().active);
}

#[tokio::test]
async fn warn_points_sum_ignores_inactive_and_other_actions() {
    let pool = test_pool().await;
    insert_mod_case(&pool, 1, 10, 99, "warn", None, 2, 100)
        .await
        .unwrap();
    let second = insert_mod_case(&pool, 1, 10, 99, "warn", None, 3, 200)
        .await
        .unwrap();
    insert_mod_case(&pool, 1, 10, 99, "timeout", None, 50, 300)
        .await
        .unwrap();
    insert_mod_case(&pool, 2, 10, 99, "warn", None, 7, 400)
        .await
        .unwrap();

    assert_eq!(sum_warn_points(&pool, 1, 10).await.unwrap(), 5);
    set_mod_case_active(&pool, second, false).await.unwrap();
    assert_eq!(sum_warn_points(&pool, 1, 10).await.unwrap(), 2);
}

#[tokio::test]
async fn mod_notes_crud() {
    let pool = test_pool().await;
    let id = insert_mod_note(&pool, 1, 10, 99, "様子見", 100)
        .await
        .unwrap();
    insert_mod_note(&pool, 1, 10, 98, "二件目", 200)
        .await
        .unwrap();
    insert_mod_note(&pool, 1, 20, 99, "別人", 300)
        .await
        .unwrap();

    let notes = list_mod_notes(&pool, 1, 10).await.unwrap();
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[0].body, "二件目");

    assert!(delete_mod_note(&pool, id).await.unwrap());
    assert!(!delete_mod_note(&pool, id).await.unwrap());
    assert_eq!(list_mod_notes(&pool, 1, 10).await.unwrap().len(), 1);
}

#[tokio::test]
async fn invite_cache_roundtrip() {
    let pool = test_pool().await;
    upsert_invite_cache(&pool, 1, "abc", Some(10), 3, 100)
        .await
        .unwrap();
    upsert_invite_cache(&pool, 1, "abc", Some(10), 4, 100)
        .await
        .unwrap();
    upsert_invite_cache(&pool, 1, "xyz", None, 0, 100)
        .await
        .unwrap();

    let mut entries = load_invite_cache(&pool, 1).await.unwrap();
    entries.sort_by(|a, b| a.code.cmp(&b.code));
    assert_eq!(
        entries,
        vec![
            InviteCacheEntry {
                code: "abc".to_string(),
                inviter_id: Some(10),
                uses: 4,
            },
            InviteCacheEntry {
                code: "xyz".to_string(),
                inviter_id: None,
                uses: 0,
            },
        ]
    );

    delete_invite_cache(&pool, "abc").await.unwrap();
    assert_eq!(load_invite_cache(&pool, 1).await.unwrap().len(), 1);
}

#[tokio::test]
async fn invite_counts_track_valid_fake_bonus_and_leaves() {
    let pool = test_pool().await;
    // 招待者 10: valid 2件（うち1件は後で退出）、fake 1件
    record_member_invite(&pool, 1, 100, Some(10), Some("a"), false, 100)
        .await
        .unwrap();
    record_member_invite(&pool, 1, 101, Some(10), Some("a"), false, 110)
        .await
        .unwrap();
    record_member_invite(&pool, 1, 102, Some(10), Some("a"), true, 120)
        .await
        .unwrap();
    // 招待者 20 の分は混ざらない
    record_member_invite(&pool, 1, 103, Some(20), Some("b"), false, 130)
        .await
        .unwrap();
    add_invite_bonus(&pool, 1, 10, 5, None, 99, 140)
        .await
        .unwrap();
    add_invite_bonus(&pool, 1, 10, -2, None, 99, 150)
        .await
        .unwrap();

    let counts = invite_counts(&pool, 1, 10).await.unwrap();
    assert_eq!(
        counts,
        InviteCounts {
            valid: 2,
            fake: 1,
            bonus: 3,
            leaves: 0,
        }
    );
    assert_eq!(counts.total(), 6);

    // 退出すると valid が減って leaves が増える
    let left = mark_member_left(&pool, 100, 200).await.unwrap();
    assert_eq!(left, Some((Some(10), Some("a".to_string()), false)));
    let counts = invite_counts(&pool, 1, 10).await.unwrap();
    assert_eq!(counts.valid, 1);
    assert_eq!(counts.leaves, 1);
    // 二重の退出記録は None
    assert_eq!(mark_member_left(&pool, 100, 300).await.unwrap(), None);
}

#[tokio::test]
async fn invite_leaderboard_orders_by_total() {
    let pool = test_pool().await;
    record_member_invite(&pool, 1, 100, Some(10), None, false, 100)
        .await
        .unwrap();
    record_member_invite(&pool, 1, 101, Some(10), None, false, 100)
        .await
        .unwrap();
    record_member_invite(&pool, 1, 102, Some(20), None, false, 100)
        .await
        .unwrap();
    add_invite_bonus(&pool, 1, 20, 3, None, 99, 100)
        .await
        .unwrap();

    let board = invite_leaderboard(&pool, 1, 10, 0).await.unwrap();
    assert_eq!(board.len(), 2);
    assert_eq!(board[0].user_id, 20); // 1 + 3 bonus = 4
    assert_eq!(board[0].counts.total(), 4);
    assert_eq!(board[1].user_id, 10);
    assert_eq!(board[1].counts.total(), 2);
}

#[tokio::test]
async fn invite_reset_scopes_to_user() {
    let pool = test_pool().await;
    record_member_invite(&pool, 1, 100, Some(10), None, false, 100)
        .await
        .unwrap();
    record_member_invite(&pool, 1, 101, Some(20), None, false, 100)
        .await
        .unwrap();
    add_invite_bonus(&pool, 1, 10, 5, None, 99, 100)
        .await
        .unwrap();

    reset_invites(&pool, 1, Some(10)).await.unwrap();
    assert_eq!(invite_counts(&pool, 1, 10).await.unwrap().total(), 0);
    assert_eq!(invite_counts(&pool, 1, 20).await.unwrap().total(), 1);

    reset_invites(&pool, 1, None).await.unwrap();
    assert_eq!(invite_counts(&pool, 1, 20).await.unwrap().total(), 0);
}

#[tokio::test]
async fn invite_ranks_crud() {
    let pool = test_pool().await;
    upsert_invite_rank(&pool, 1, 500, 10).await.unwrap();
    upsert_invite_rank(&pool, 1, 501, 5).await.unwrap();
    upsert_invite_rank(&pool, 1, 500, 12).await.unwrap();
    assert_eq!(
        list_invite_ranks(&pool, 1).await.unwrap(),
        vec![(501, 5), (500, 12)]
    );
    assert!(delete_invite_rank(&pool, 1, 500).await.unwrap());
    assert!(!delete_invite_rank(&pool, 1, 500).await.unwrap());
}

#[tokio::test]
async fn user_xp_accumulates_and_tracks_cooldown() {
    let pool = test_pool().await;
    assert_eq!(get_user_xp(&pool, 1, 10).await.unwrap(), UserXp::default());

    let total = add_user_xp(&pool, 1, 10, 20, Some(1000)).await.unwrap();
    assert_eq!(total, 20);
    // クールダウン時刻を渡さない加算では last_message_at は変わらない
    let total = add_user_xp(&pool, 1, 10, 50, None).await.unwrap();
    assert_eq!(total, 70);
    assert_eq!(
        get_user_xp(&pool, 1, 10).await.unwrap(),
        UserXp {
            xp: 70,
            last_message_at: 1000,
        }
    );

    set_user_xp(&pool, 1, 10, 5).await.unwrap();
    assert_eq!(get_user_xp(&pool, 1, 10).await.unwrap().xp, 5);

    // 発言 XP: クールダウン中は加算されない
    assert_eq!(
        add_message_xp(&pool, 1, 10, 10, 1030, 60).await.unwrap(),
        None
    );
    assert_eq!(get_user_xp(&pool, 1, 10).await.unwrap().xp, 5);
    assert_eq!(
        add_message_xp(&pool, 1, 10, 10, 1060, 60).await.unwrap(),
        Some(15)
    );
    // 同じ時刻の2通目は弾かれる（同時に届いた連投の重複加算を防ぐ）
    assert_eq!(
        add_message_xp(&pool, 1, 10, 10, 1060, 60).await.unwrap(),
        None
    );
    // 初めての発言は行が無くても加算される
    assert_eq!(
        add_message_xp(&pool, 1, 99, 7, 2000, 60).await.unwrap(),
        Some(7)
    );
    // 他ギルドには影響しない
    assert_eq!(get_user_xp(&pool, 2, 10).await.unwrap().xp, 0);
}

#[tokio::test]
async fn xp_leaderboard_and_position() {
    let pool = test_pool().await;
    add_user_xp(&pool, 1, 10, 300, None).await.unwrap();
    add_user_xp(&pool, 1, 20, 900, None).await.unwrap();
    add_user_xp(&pool, 1, 30, 100, None).await.unwrap();

    let board = xp_leaderboard(&pool, 1, 2, 0).await.unwrap();
    assert_eq!(board, vec![(20, 900), (10, 300)]);
    assert_eq!(xp_rank_position(&pool, 1, 900).await.unwrap(), 1);
    assert_eq!(xp_rank_position(&pool, 1, 300).await.unwrap(), 2);
    assert_eq!(xp_rank_position(&pool, 1, 50).await.unwrap(), 4);
}

#[tokio::test]
async fn level_roles_crud() {
    let pool = test_pool().await;
    upsert_level_role(&pool, 1, 500, 10).await.unwrap();
    upsert_level_role(&pool, 1, 501, 5).await.unwrap();
    upsert_level_role(&pool, 1, 500, 12).await.unwrap();
    assert_eq!(
        list_level_roles(&pool, 1).await.unwrap(),
        vec![(501, 5), (500, 12)]
    );
    assert!(delete_level_role(&pool, 1, 500).await.unwrap());
    assert!(!delete_level_role(&pool, 1, 500).await.unwrap());
}

#[tokio::test]
async fn quarantine_roundtrip() {
    let pool = test_pool().await;
    assert_eq!(get_quarantine(&pool, 1, 10).await.unwrap(), None);

    insert_quarantine(&pool, 1, 10, &[111, 222], Some("nuke"), 99, 1000)
        .await
        .unwrap();
    assert_eq!(
        get_quarantine(&pool, 1, 10).await.unwrap(),
        Some(vec![111, 222])
    );
    let list = list_quarantine(&pool, 1).await.unwrap();
    assert_eq!(list, vec![(10, Some("nuke".to_string()), 99, 1000)]);

    assert!(delete_quarantine(&pool, 1, 10).await.unwrap());
    assert!(!delete_quarantine(&pool, 1, 10).await.unwrap());
    assert_eq!(get_quarantine(&pool, 1, 10).await.unwrap(), None);
}
