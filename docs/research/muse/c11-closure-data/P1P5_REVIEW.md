# Cycle 11 独立レビュー指摘 P1〜P5 対応精査（独立レビュアー）

- 対象: `~/workspace/shogi/rust-tsume-c11-closure`、ブランチ `research/c11-closure-e18-c115`、起点コミット `305bffe`
- 対応コミット: `f67d190`（Independent-review fixes P1-P5）
- 主張の出所: `docs/research/muse/REVIEW_RESPONSE_C11.md`
- 行番号はすべて **HEAD（305bffe）版 `src/soundness.rs`（3,304 行）** のもの。作業ツリー版は下記「全体注記」のとおりレビュー中に他作業の未コミット変更が入ったため、純粋な HEAD 検証は `git archive HEAD` のコピー（/tmp）で別途実施した。
- 検証方法: 実コード全経路の追跡、`cargo test --release --test cycle11_review_regression` の既定／`--features research-unsound` 両ビルド実行、クリーンチェックアウト再現。

## 全体注記（検証環境の実状態）

1. レビュー開始時点では `src/soundness.rs` は HEAD と一致（3,304 行）していたが、レビュー実施中に作業ツリーへ **未コミットの C11-5 変更（+375 行、3,553 行、`git status` で ` M src/soundness.rs`）** が入った。これは P1〜P5 対応とは別の作業であり、本レビューの行番号・判定は HEAD 版に基づく。対象ツリーで直接実行したテスト（既定 5 件合格）はこの変更混入後の状態での結果であり、HEAD 純粋版の結果はアーカイブコピーで取り直した（項目 6）。
2. `examples/rev11_hunt.rs`（603 行）は **未追跡（`??`）** のままである。これが P3 の重大発見につながる（項目 3）。

---

## 1. P1 — refresh_req_store の非収束時全消去

**判定: 適合**（軽微な文書不整合 2 件あり、下記）

根拠:

- 非収束経路は仕様どおり実装されている。`refresh_req_store`（`src/soundness.rs:2071`）は `converged` フラグを持ち、sweep cap 到達時は `:2204-2212` で `req_store_nonconverged += 1`、全スロット `*slot = None`、`req_certs_stored = 0`、`req_sets_stored = 0`、スナップショットを現行値へ更新して return する。収束時は `:2214-2228` で certs/sets を数えて保存する。
- sweep cap override は決定的である。`:2124` `let sweep_cap = self.req_sweep_cap.unwrap_or(100)`、`:2126` `for _sweep in 0..sweep_cap`。cap=0 ではループが 1 回も回らず `converged` は false のままとなり、必ず非収束経路に入る。トリックや確率依存はない。
- 回帰テストは空回りしていない。`tests/cycle11_review_regression.rs` の `p1_forced_nonconvergence_stores_nothing_and_stays_sound` は GHI 反例＋GHI family 40 件の全件で `req_certs_stored == 0` かつ `req_store_nonconverged >= 1` を assert する。後者がなければ（= refresh 自体が呼ばれていなければ）テストは落ちるので、「経路を踏んだこと」自体が検証されている。対照テスト `p1_normal_refresh_converges_and_stores` は通常時に `req_store_nonconverged == 0` かつ `req_certs_stored > 0` を assert し、強制経路との分離も確認できる。
- 実測: 既定ビルド・feature ビルドとも両テスト合格（項目 6）。

軽微な不整合（重大度: 低）:

- 文書の回帰テスト名が実在しない。`REVIEW_RESPONSE_C11.md` は `p1_normal_refresh_converges_and_stays_sound` と書くが、実テスト名は `p1_normal_refresh_converges_and_stores`。
- 文書は override を `Some(0)` と書くが、公開 API は `set_req_sweep_cap_override(cap: usize)`（`:2790-2792`、内部で `Some(cap)` 化）であり、テストも `set_req_sweep_cap_override(0)` と呼ぶ。機能への影響はない。
- 対照テストは 1 グラフ（GHI 反例）のみで「通常時は保存される」ことを示す。強制側 41 件に比べ薄いが、P1 の主張範囲では足りる。

## 2. P2 — Req store の陳腐化ガードと trust 合成ガード

**判定: 部分的**（実装された部分は仕様どおり。ただし失効条件の列挙にコード上カバーされない経路が残り、文書の「closed」表現は過大。また stale ガードには回帰テストがない）

適合している部分:

- スナップショットガード: `incl_lookup` の Req arm（`:1383-1386`）は `(struct_version, invalidations) != req_store_snap` のとき `req_stale_skips += 1` して store を丸ごとスキップ（実際は incl_lookup 全体を `None` で打ち切るため、文書の「Req arm がスキップ」より保守的で安全側）。
- 候補の現行性再確認: `:1393-1408` で候補の現在の raw pn/dn で decided でないものと `masked(idx)` を除外し、読む集合は現在の方向（`n.pn == 0` なら pn 側）のものだけ。文書の失効条件 4（方向反転）はこの再確認と「反対方向の保存集合は空」という構成で実際に守られている。
- trust 合成ガード（materialize→certification の伝播を追跡済み）: `incl_lookup` は冒頭 `:1370` で `incl_via_req = false` に戻し、Req ヒット時のみ `:1409` で true にする。materialize の inclusion 経路 `:1504-1507` は `cert_incl_trust && !incl_via_req` のときだけ `trusted` へ登録する。certification 側の入口は `derivation_certifiable:1641` と `cert_rec:1718` の `trust_valid` のみで、登録されなかったエントリがここを通ることはない。**新規登録に関する限り、Req ヒットは trust-mark されない**。
- 条件 1〜3 のうち、SCC merge（`on_merge:1576` の `struct_version += 1`）、search 内 re-materialization（`:2742`）、Generation モードの版上げ（`:1602`）、validate の decertification 失敗（`:2387` の `invalidations += failures`）はいずれもどちらかのカウンタを実際に上げることを確認した。

### 新たに見つけた、カバーされていない失効条件（文書の条件 1〜6 に無いもの）

陳腐化ガードは `(struct_version, invalidations)` の変化でしか発火しないが、refresh（`validate_decided` 末尾 `:2391`）の**後、次の validate までの search フェーズ内**で、どちらのカウンタも上げずに arena を書き換える経路が複数ある。この間 `incl_lookup` はスナップショット一致のまま stale な store を参照しうる。

- **(a) expand の子リンク生成（重大度: 中）**: `expand:2428` は `discovered[gid] = true`（`:2431`）、`node.children = kids`（`:2486`）、子なしノードの terminal 化（pn=INF, dn=0）を無条件に行うが、SCC merge が起きなければ（`changed` が空、または `local_scc` で refresh 自体を省略）`struct_version` は上がらない。文書の条件 5 は「未展開エントリの展開は保存集合に寄与しない」とするが、これは候補エントリ自身については正しい（未決定エントリの保存値は `None`）ものの、展開に伴う子リンク生成と terminal 化による decided 化は条件 5 の文面ではカバーされていない。
- **(b) aggregate の値・decidedness 反転（重大度: 中）**: `aggregate:2500` は pn/dn と history_dependent を書き換えるがカウンタを上げない。文書の条件 6 は「Req 集合は数値でなく decidedness パターンに依存するので値変化の影響を受けない」とするが、aggregate は decidedness パターンそのものを（子の変化を通じて）反転させうる。条件 6 の主張は「純粋な数値変化」には正しくても、decidedness 反転を値変化と同一視して除外している点で過大である。
- **(c) search の repetition 直接書き込み（重大度: 中）**: `search` 内の repetition 処理（`:2679`、`:2690` ほか And／Or 単独子／Or 複数子の各分岐）は対象エントリへ `dn = 0, pn = G_INF, history_dependent = true` を直接書き、未決定→dn 決定への decidedness 変化を起こすがカウンタを上げない。これは (b) と並ぶ、条件 6 の想定外の経路である。
- **(d) materialize の masked エントリ差し替え（重大度: 低〜中）**: shared ヒットが masked の場合、materialize（`:1470-1514`）は fresh node で `shared` と keyed index を上書きするが `struct_version` を上げない。search 側の re-materialization（`:2742`）は上げるのに、expand 経由のこちらは上げないという非対称がある。条件 1 の「re-materialization は struct_version を上げる」という記述は search 経由についてのみ真である。

影響の限定: 判定の健全性は最終的に `validate_decided` が現行リンクで certification をやり直すことに依存しており（文書の Residual honesty の記述どおり）、上記の stale 窓が単独で誤判定を生む経路は本レビューでは確認できなかった。実害の主域は完全性・性能と、trust との合成である。したがって重大度は中とするが、文書の「Both channels are now closed or counted」は**過大申告**である。正しくは「merge／search 内 re-materialization／decertification の 3 経路は閉じた。search フェーズ内の expand／aggregate／repetition 書き込みは未捕捉」である。

### その他の P2 の抜け

- **stale ガードに回帰テストがない（重大度: 中）**: `tests/` 全体を検索しても `req_stale_skips` を assert するテストは存在しない。ガードを削除しても回帰スイートは全件合格する。P2 の回帰として文書が挙げるのは trust-mark テストのみで、stale ガードは無検証である。
- **既存 trust-mark は消去されない（重大度: 低〜中、ただし `research-unsound` 内のみ）**: ガードは Req ヒット時の「新規登録」を止めるだけで、`trusted` に既にある mark は残る。先に signature-inclusion で mark されたエントリが後に Req ヒットしても、`trust_valid`（`:1326`、naive 時は epoch も無視）はその mark で certification を短絡しうる。「Req ヒットが trust で certify されない」ことまでは保証されていない。文書の "NEVER trust-marked" は登録行為については正確だが、効果まで読むと過大である。
- **blind_always 経路は `incl_via_req` を見ない（重大度: 低、`research-unsound` 内のみ）**: materialize 冒頭の blind_always 分岐（`:1456-1461`）は `cert_incl_trust` だけで無条件に mark する。この経路自体が正当化不能な positive control であり実害は限定的だが、「Req ヒットは trust-mark されない」の例外経路として記録する。
- **P2 テストの検出力（重大度: 低）**: `p2_req_hits_are_never_trust_marked` は `cert_req_reuse + trust + trust_naive` のみ有効化し、signature-inclusion や blind を有効化しない。この構成では mark の生成経路自体が Req 経路しかありえず、`trust_fires == 0` はかなりの部分が構成上自明である。`req_checks > 0` の assert があるため Req arm の行使自体は検証されているが、上記「既存 mark の再利用」や blind_always との合成はこのテストでは検出できない。また同テストは `#[cfg(feature = "research-unsound")]` のため、**既定ビルドでは実行されない**（既定 5 件 vs feature 6 件で実測確認）。

## 3. P3 — unsound setter 群の feature 化

**判定: 部分的**（feature 化そのものは適合。ただしハーネス 1 件が未コミットで、クリーンチェックアウトではブランチ全体がビルド不能という重大な欠落がある）

適合している部分:

- 5 つの setter はすべて `#[cfg(feature = "research-unsound")]` の背後にある: `set_cert_incl_reuse_rev:2795`、`set_cert_incl_trust:2806`、`set_cert_incl_trust_naive:2812`、`set_cert_incl_blind:2818`、`set_cert_incl_blind_always:2824`。内部フィールドは private で、他に unsound モードへ到達する公開経路は見つからなかった。
- sound な arm は feature 側へ誤って入っていない: `set_cert_incl_reuse:2781`、`set_cert_incl_decided_only:2800`、`set_cert_req_reuse`（blind_always の直後、cfg なし）はいずれも無条件に公開されている。
- `Cargo.toml` は `trust_eval`、`blind_eval`、`incl_eval`、`rev11_hunt` の 4 ハーネスすべてに `required-features = ["research-unsound"]` を付けている。実測でも既定ビルドでは対象 example がスキップされ、feature ビルドでは 4 件とも `cargo check --examples` が通る（ファイルが存在する環境において）。
- 到達不能性の実測: 回帰テストが既定 5 件／feature 6 件と変わることが、feature なしでは trust setter を使うテスト自体がコンパイル対象から外れることの傍証になる。

重大な欠落:

- **`examples/rev11_hunt.rs` がコミットされていない（重大度: 高）**: `f67d190` は `Cargo.toml` に `rev11_hunt` の `[[example]]` を追加したが、ファイル本体（603 行）は未追跡のままである。`git archive HEAD` のクリーンコピーでは `cargo test` が manifest 段階で失敗する（"can't find `rev11_hunt` example at `examples/rev11_hunt.rs`"）。つまり **HEAD のブランチは単独ではビルド不能**であり、コミットメッセージの「Full suite: 164 passed default, 165 with research-unsound」は未追跡ファイルが存在する著者の作業ツリーでしか再現しない。文書の「The harnesses that use them carry required-features」は Cargo.toml の記述としては正しいが、ハーネス実体が版管理に無い以上、P3 対応は納品状態として未完である。
- 付随事項（重大度: 低）: `set_req_sweep_cap_override:2790` の doc コメントが入れ替わっている。「UNSOUND reverse inclusion」の説明文が override 側に付き、`set_cert_incl_reuse_rev` 本体には doc が無い。機能影響はないが、P3 の境界（どれが unsound か）を doc で追う読み手には紛らわしい。

## 4. P4 — share_key の raw キーと norm_sig の分離

**判定: 適合**（実装は完全。ただし回帰テストは修正を固定できていない、下記）

根拠:

- 分離は実コードで成立している。`share_key:1250` は FullHistory で `path.to_vec()`（raw、順序保持）、incremental 系の bounded-signature fallback（`:1273-1277`）でも raw の full path を返す。一方 inclusion 側は `norm_sig:1076`（sort_unstable＋dedup）を使う。
- `is_subset:1083` の呼び出しは `incl_lookup` 内の 2 箇所（`:1426`、`:1428`）だけであり、両引数の前提は常に満たされる:
  - `sig_new` 側: 唯一の呼び出し元 materialize が `:1494` で `norm_sig(&key.1)` を渡す。FullHistory／fallback のどちらの raw キーでもここで正規化される。
  - `sig_s` 側（keyed index）: index への登録は `:1513` の `keyed_insert(gid, &norm_sig(&key.1), idx)` のみで、保存される signature は常に正規化済み。文書の「keyed index 側も norm_sig を使う」は真である。
- certification 側の `sig_of`（shared の raw キー）は `is_subset` を使わず `contains` 判定のみ（`:1700`、`:2039`）なので、raw のままでも前提問題は生じない。Req arm も HashSet 包含判定であり sorted 前提を持たない。

テストの弱さ（重大度: 低〜中）:

- `p4_full_history_inclusion_stays_sound` と `p4_bounded_signature_fallback_stays_sound` はどちらも「誤判定が出ないこと」だけを assert し、`incl_hits > 0` 等の再利用の発火を assert しない。文書自身が認めるとおり未修正時の故障モードは false negative のみ（= 健全性は壊れない）なので、**この 2 テストは norm_sig を外しても合格してしまう**。修正の存在を固定する回帰としては機能していない。発火件数の assert 追加が望ましい。

## 5. P5 — 計測改善

**判定: 部分的**（文書自身が IN PROGRESS と明示しており、その範囲では正直。完了済み部分は実装と一致）

根拠:

- 証明書数の SUM 化は実装されている。`examples/antichain_eval.rs:96` `a.certs += s.req_certs_stored`（`:97` の sets も同様）。旧 max 方式の痕跡はない。
- Req arm 専用タイマー `req_us` は `soundness.rs:944` にあり、Req arm 内（`:1408`、`:1414`）で加算され、antichain_eval が `:98` で集計し、`:118-120` の出力行に `req_us`、`stale`、`nonconv` をコーパス（label×variant）単位で出す。文書の「per corpus」報告は実装と一致する。
- 未完了の正直さ: 見出し自体が "IN PROGRESS" で、`seed17 per-scheme RSS (process-isolated VmHWM): TBD — filled by the E18 re-run.` と未完了が明示されている。clone load を C12 target と位置づける記述も含め、完了済みに見せる書き方はしていない。この点は適合である。
- 残件の確認: seed17 方式別 RSS は本レビュー時点でも `REVIEW_RESPONSE_C11.md` 内で TBD のままであり、E18 再実行の結果で埋まった形跡は文書内に無い。P5 はしたがって未完了が正しい状態である。

細部（重大度: 低）:

- `req_us` は二重計上されうる。materialize は `incl_lookup` 全体の時間を `incl_us` に加算しており、Req arm の時間は `req_us` と `incl_us` の両方に入る。antichain_eval は `incl_us` を表示しないため実害は小さいが、「Req arm 専用タイマー」という表現は incl_us との関係では正確でない。

## 6. 全体 — テスト実行結果と過大申告の総括

テスト実測（`cargo test --release --test cycle11_review_regression`）:

| 環境 | 結果 |
|---|---|
| 対象ツリー（未追跡 rev11_hunt.rs あり、C11-5 未コミット変更混入後）・既定 | 5 passed, 0 failed（p2 は cfg 外で不実行） |
| HEAD クリーンコピー＋rev11_hunt.rs を補ったもの・既定 | 5 passed, 0 failed |
| 同上・`--features research-unsound` | 6 passed, 0 failed（`p2_req_hits_are_never_trust_marked` を含む） |
| HEAD クリーンコピー（rev11_hunt.rs なし） | **ビルド不能**（manifest エラー、項目 3） |

つまり「全件合格」は、未追跡ファイルが存在する環境では真、ブランチ単独では検証自体が成立しない。

過大申告の一覧（文書の主張 ＞ 実コード）:

1. **（高）P3**: 「ハーネスに required-features が付いている」で対応完了としているが、`rev11_hunt` の実ファイルが未コミットで HEAD はビルド不能。
2. **（中）P2**: 「Both channels are now closed or counted」は過大。search フェーズ内の expand／aggregate／repetition 書き込み／materialize 差し替えはどちらのカウンタでも捕捉されず、stale 窓が残る（項目 2 (a)〜(d)）。また stale ガードには回帰テストがない。
3. **（低）P2**: "Req-arm hits are NEVER trust-marked" は新規登録については真だが、既存 mark の再利用と blind_always 経路の例外があり、効果まで含めると過大。
4. **（低）P1**: 回帰テスト名の誤記（`..._and_stays_sound` vs 実名 `..._and_stores`）と override の `Some(0)` 表記。実体は正しい。
5. **（低）P4**: 回帰テストは修正を固定できない（norm_sig を外しても合格する）。実装自体は適合。
6. 逆に、P5 の未完了表示（IN PROGRESS／TBD）と P1 の「旧挙動でも誤判定は観測されていない」という留保、P2 の Residual honesty（健全性は store に依存しない）は、実コードと矛盾しない正直な記述として確認できた。

## 判定一覧

| 項目 | 判定 | 要点 |
|---|---|---|
| P1 | 適合 | 全消去・ゼロ化・記録・決定的 override・実効ある回帰、すべて確認。文書の小誤記 2 件のみ |
| P2 | 部分的 | snapshot ガードと trust 新規登録ガードは実装どおり。失効条件 (a)〜(d) が未捕捉、stale ガード無テスト、「closed」は過大 |
| P3 | 部分的 | 5 setter の gating と sound arm の非 gating は適合。rev11_hunt.rs 未コミットで HEAD ビルド不能（高） |
| P4 | 適合 | raw キーと norm_sig の分離は両経路・index 側とも完全。回帰テストは修正を固定できない（低〜中） |
| P5 | 部分的 | SUM 化・req_us・コーパス別 stale/nonconv は実装済み。seed17 RSS は TBD のまま未完了（文書も明示） |
| 全体 | 部分的 | テストは条件付きで全件合格。過大申告は上記 5 件、うち高 1 件・中 1 件 |

## 推奨フォローアップ

1. `examples/rev11_hunt.rs` をコミットし、クリーンチェックアウトで full suite を再実行してから P3 を完了扱いにすること。
2. P2 の未捕捉経路 (a)〜(d) について、どれかを `struct_version` 側に寄せるか、文書の条件 5・6 と「closed」表現を実態に合わせて修正すること。あわせて `req_stale_skips >= 1` を assert する回帰テストを追加すること。
3. P4 の 2 テストに `incl_hits > 0`（fallback 経路では fallback 下での発火）の assert を追加し、norm_sig の回帰を固定すること。
