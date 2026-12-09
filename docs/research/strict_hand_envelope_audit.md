# StrictHandEnvelope 独立健全性監査報告（Phase SH-6）

- **対象ブランチ**: `feat/sh-engine-phase6`（起点 `8f645ec`）
- **監査対象**: `src/proof.rs` (`BoardCoreKey`, `StrictHandEnvelope`, `check_dag_strict_ctl`, `verify_dag_covering_rec`, `verify_proof_dag_covering`), `src/sh_rust.rs` (`extract_rec`), `src/sh_native.rs` (`extract_sh_native_dag_rec`), `src/tt_dfpn.rs` (`pack_hand`, `unpack_hand`, `hand_geq`, `adjust_atk_hand_back_or`, `adjust_def_hand_back_and`, `MAX_HAND`), `src/movegen.rs` (`can_drop_interposition_of_kind`)
- **監査方式**: 独立した形式検証・健全性監査サブエージェントによる5軸アドバーサリアル精査＋修正・回帰テスト検証

---

## 1. 監査対象5軸と確認された不変条件

| 軸 | 検証項目 | 監査結果・修正後ステータス |
|---|---|---|
| 1 | 履歴依存性（GHI）と循環 | **健全（修正・不変条件固定済み）**。`extract_rec` は post-order で構築完了後にのみ `memo` へ登録するため `ProofId` 循環を生成しない。`check_dag_strict_ctl` / `verify_dag_covering_rec` は `visiting[idx]` を `ok_memo` 参照より厳密に先行チェックするため、異持駒経由の `ProofId` 循環も拒否される。 |
| 2 | 千日手・`upper_bound`・PV復元 | **P1修正済み**。同一 `(ProofId, BoardCoreKey)` かつ `env.covers` が真の2局面では全 `Defend` ノードの合法手集合が一致し `ub`/`next_step` は厳密に正当。ただし `slot.len() < 16` 上限超過時の PV 途中打ち切り（P1）を検出し、`overflow_steps` 退避と `pv.len() < upper_bound`＋最終詰みアサートで解消した。 |
| 3 | 打ち歩詰め（uchifuzume） | **健全（修正・強化済み）**。攻方玉なしでは歩打ち `P*sq` が常に隣接王手（合駒不可）のため玉方応手は盤上移動のみとなり、Attack 段での打ち歩詰め可否は持駒増減に対して不変（詳細は下記「補足: Attack 段における打ち歩詰め判定の不変性論証」参照）。攻方玉ありでは `StrictHandEnvelope::exact` へフォールバックし、さらに `atk_max` を追加して攻方・玉方とも完全一致に厳密化した。 |
| 4 | 合駒（`Defend` ノード） | **P0/P1修正済み**。王手下・攻方玉なし・標準40枚範囲では `[def_min, def_max]` が全カバー局面で `legal_moves` 完全一致を保証。非王手 `Defend`/`Mated` ルートで `can_drop_interposition_of_kind` が全駒種 `false` となり `def_max = MAX_HAND` に抜ける P0、および末尾クランプによるサイレント緩和（P1）を検出し、ともに `exact` フェイルクローズへ修正した。 |
| 5 | 持駒支配の再帰的保存条件 | **P1修正済み**。`pack_hand`/`hand_geq` の 28-bit 並列ボロー比較は `MAX_HAND = [18,4,4,4,4,2,2]` 範囲内で数学的に厳密。人工局面で持駒が `MAX_HAND` を超過する際の `.min(MAX_HAND[k])` 飽和による下界緩和・ビットクランプ衝突（P1）を検出し、`hands_within_standard_bounds(board)` ガードと `+1` 飽和検知による `exact` フォールバック・メモ化スキップで解消した。 |

---

## 2. 検出された全指摘事項と修正内容

### [P0] 非王手 `Defend` / `Mated` 局面での `can_drop_interposition_of_kind` 前提崩れ
- **反例**: 攻方玉なし・非王手の玉方手番（`cur_def[Pawn] == 0`）を `for_defend` / `for_mated` に渡すと `can_drop_interposition_of_kind` が `checkers.len() == 0` で `false` を返し `def_max[Pawn] = 18` となる。同一盤面で `cur_def[Pawn] == 1` の局面がヒットすると、非王手ゆえ盤上の任意空きマスへの歩打ちが合法手として増えているのに DAG に応手がなく誤通過する。
- **修正 (`src/proof.rs`)**: `for_mated` / `for_defend` の冒頭で `board.turn != attacker.opp() || !in_check(board, attacker.opp())` を検査し、`Self::exact(board, attacker)` へフォールバック。

### [P1] `MAX_HAND` 飽和と `pack_hand` ビット幅クランプによる下界緩和・エイリアシング
- **反例**: 人工局面で飛車3枚持ち（`> MAX_HAND[6] = 2`）のとき、`adjust_atk_hand_back_or` / `adjust_def_hand_back_and` の `(2 + 1).min(2) = 2` 飽和が下界 `atk_need` / `def_min` を不健全側に緩和し、4枚と3枚が `HAND_MASKS[6] = 3` で同一パック値に衝突する。
- **修正 (`src/proof.rs`, `src/sh_rust.rs`, `src/sh_native.rs`)**:
  - `hands_within_standard_bounds(board)` を新設し、標準上限超過局面では `StrictHandEnvelope` メモ化・共有を無効化。
  - `for_attack` / `for_defend` の打ち手逆算で `child_need[idx] >= MAX_HAND[idx]` / `raw_cmin[idx] >= MAX_HAND[idx]` なら飽和前に `Self::exact` へフォールバック。

### [P1] `StrictHandEnvelope::exact` の攻方上界欠如と `for_defend` 末尾サイレントクランプ
- **反例**: (a) `StrictHandEnvelope` に `atk_max` がないため、`exact()` でも `cur_atk' > cur_atk` が `covers()` にヒットしていた。(b) `for_defend` 末尾の `if def_min[k] > cur_def[k] { def_min[k] = cur_def[k]; }` 等は子包絡線不変条件の破綻をサイレントに拡張して隠蔽していた。
- **修正 (`src/proof.rs`)**:
  - `StrictHandEnvelope` に `pub atk_max: u32` を追加し、`exact()` が攻方・玉方とも完全一致のみを被覆するよう厳密化。
  - `for_defend` 末尾のサイレント拡張を削除し、不変条件違反時は `debug_assert!(false)`＋`Self::exact` でフェイルクローズ。

### [P1] `verify_proof_dag_covering` の `slot.len() < 16` 上限による PV 復元途中打ち切り
- **反例**: 攻方玉あり（`exact` フォールバック）等で同一 `(ProofId, BoardCoreKey)` に17通り以上の持駒状態が合流すると、17件目以降が `ok_memo` に保存されず、末尾の PV 復元ループが `None` で途中終了する。
- **修正 (`src/proof.rs`)**: `overflow_steps: HashMap<(ProofId, ExactBoardKey), Option<(Move, ProofId)>>` を導入し、16件超過時および非標準持駒時の遷移ステップを欠落なく退避。ループ条件を `while pv.len() < upper_bound` とし、終了時に詰み到達を `debug_assert!` で検証。

### [P1 確認済み不変条件] `visiting[ProofId]` の先行チェック
- `check_dag_strict_ctl` および `verify_dag_covering_rec` の入口で `visiting[idx]` を `ok_memo` 参照より厳密に先行評価していることを確認し、回帰テストで固定。

---

## 3. 補足: Attack 段における打ち歩詰め（uchifuzume）判定の不変性論証

`StrictHandEnvelope::for_attack(board, mv, child_env)` が被覆する任意の2局面 $b$（証人局面）と $b'$（同一 `BoardCoreKey`・`env.covers(b') == true`）の間で、攻方の着手 `mv` が「$b$ では合法王手なのに $b'$ では打ち歩詰め反則へ変化する」ことが起こらない理由を、Attack 段の分岐ごとに整理する。

1. **攻方玉が存在する場合（`board.king_sq(attacker).is_some()`）**:
   - `for_attack` は即座に `StrictHandEnvelope::exact(board, attacker)`（`atk_min == atk_max == cur_atk` かつ `def_min == def_max == cur_def`）へフォールバックする。
   - したがって $b'$ は盤面・双方持駒とも $b$ と完全一致し、打ち歩詰めを含む合法性判定は自明に一致する。
2. **攻方玉が存在せず、`mv` が歩打ち以外の指し手の場合**:
   - 打ち歩詰め規則の対象外。非歩の駒打ち `k` については `for_attack` が `atk_min[k] >= 1` を課すため $b'$ でも持ち駒が存在し、行き所のない駒・盤上駒の移動合法性は `BoardCoreKey`（盤上配置・手番）のみで決まる。
3. **攻方玉が存在せず、`mv` が歩打ち `P*sq` の場合**:
   - **二歩・最奥段**: 盤上の筋上の歩配置と着手先段のみに依存するため、同一 `BoardCoreKey` の $b, b'$ で一致する。また `for_attack` により `atk_min[Pawn] >= 1` が保証されるため $b'$ でも歩を所持している。
   - **打ち歩詰めの定義**: `P*sq` が打ち歩詰め反則となる必要十分条件は、歩を `sq` に配置した直後の局面 $\mathrm{after}(b')$ において玉方玉が王手されており、かつ玉方の合法応手集合 $\mathrm{evasion\_moves}(\mathrm{after}(b'))$ が空であることである。
   - **合駒の非存在（隣接王手性）**: 歩の利きは前方 1 マスのみであるため、王手となる歩打ち `P*sq` は必ず玉方玉の直前（距離 1）への隣接王手となる。玉と歩の間に空きマスが存在しないため、$\mathrm{after}(b)$・$\mathrm{after}(b')$ のいずれにおいても**玉方の打ち合駒は一切合法になり得ず**、玉方の合法応手は「玉の盤上移動」または「盤上駒による `sq` の捕獲」に限られる。
   - **盤上応手集合の持駒独立性**: 攻方玉が存在しないため、玉方の盤上応手の合法性（玉の移動先への攻方利き・盤上駒のピン解除）は盤上配置のみに依存し、攻方持駒 `atk`・玉方持駒 `def` のいずれにも依存しない。$b$ と $b'$ は同一 `BoardCoreKey` を持つため $\mathrm{after}(b)$ と $\mathrm{after}(b')$ の盤上配置は完全一致し、
     $$\mathrm{evasion\_moves}(\mathrm{after}(b')) = \mathrm{evasion\_moves}(\mathrm{after}(b))$$
     が厳密に成立する。
   - **結論**: 証人局面 $b$ で `P*sq` が合法王手である（すなわち `evasion_moves(after(b))` が非空であり、有効な `ProofDag` において `Attack(P*sq, child)` の子は必ず `Defend` ノードであって `Mated` にならない）ならば、`evasion_moves(after(b'))` も同一の非空集合となるため、$b'$ において `P*sq` が打ち歩詰め反則へ変化することはあり得ない。

---

## 4. 追加した回帰テスト（`src/proof.rs::strict_hand_envelope_audit_tests`）

1. `audit_p0_non_check_defend_and_mated_fall_back_to_exact`
2. `audit_p1_over_max_hand_disables_envelope_sharing`
3. `audit_p1_attacker_king_forces_exact_envelope`
4. `audit_p1_proof_id_cycle_across_hands_is_rejected`
5. `audit_p1_covering_overflow_preserves_steps_past_16_entries`

すべて `cargo test --release --lib --features sh-native` にて 57/57 PASS を確認済み（回帰テストによる動作確認であり、上記 1〜3 節の数学的論証を補完する位置づけ）。
