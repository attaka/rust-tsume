/*
 * C FFI bridge to shtsume v1.2.7e (MIT License, Copyright (c) 2022-2025 Hkijin).
 * Exposes an in-process, reusable-TT entry point and read-only TT proof query
 * helper for rust-tsume's `sh-native` backend (Phase SH-2/SH-4).
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include <stdbool.h>
#include <time.h>

#include "shtsume/source/shogi.h"
#include "shtsume/source/usi.h"
#include "shtsume/source/shtsume.h"
#include "shtsume/source/ndtools.h"

/* Normally defined in nmain.c (which is excluded when linking as a library). */
bool g_commandline = true;

typedef struct {
    int32_t  verdict;     /* -1=illegal, 0=unknown, 1=mate, 2=nomate */
    int32_t  plies;       /* reported mate plies (0 if non-mate) */
    uint64_t nodes;       /* g_tsearchinf.nodes */
    uint64_t tt_entries;  /* g_tbase->num */
    uint32_t redundant;   /* 1 if g_redundant (surplus hand mate) */
    uint32_t pv_len;      /* number of USI moves written into pv_buf */
    char     pv_buf[8192];/* space-separated USI moves */
} sh_ffi_result_t;

static bool     st_initialized = false;
static uint64_t st_cached_mb   = 0;

void sh_ffi_init(void) {
    if (st_initialized) return;
    g_commandline   = true;
    g_info_interval = 60;
    g_pv_length     = PV_LENGTH_DEFAULT;
    g_out_lvkif     = false;
    g_summary       = false;
    g_disp_search   = false;
    g_debug_enable  = false;
    g_mt_min_pn     = LEAF_PN_DEFAULT;
    g_n_make_tree   = MAKE_REPEAT_DEFAULT;
    g_search_level  = 0;

    create_seed();
    init_distance();
    init_bpos();
    init_effect();
    srand(1);
    g_mtt = create_mtt(MTT_SIZE);
    st_initialized = true;
}

void sh_ffi_solve(
    const char *sfen,
    uint64_t tt_mb,
    int32_t time_limit_ms,
    uint8_t search_level,
    sh_ffi_result_t *out
) {
    memset(out, 0, sizeof(*out));
    sh_ffi_init();

    if (tt_mb < TBASE_SIZE_MIN) tt_mb = TBASE_SIZE_MIN;
    if (tt_mb > TBASE_SIZE_MAX) tt_mb = TBASE_SIZE_MAX;

    if (!g_tbase || st_cached_mb != tt_mb) {
        if (g_tbase) {
            destroy_tbase(g_tbase);
            g_tbase = NULL;
        }
        uint64_t size = tt_mb * MCARDS_PER_MBYTE - 1;
        g_tbase = create_tbase(size);
        st_cached_mb = tt_mb;
    } else {
        initialize_tbase(g_tbase);
    }
    init_mtt(g_mtt);

    g_usi_hash     = tt_mb;
    g_search_level = search_level;
    g_time_limit   = (time_limit_ms <= 0) ? TM_INFINATE : time_limit_ms;
    g_out_lvkif    = false;
    g_summary      = false;
    g_disp_search  = false;
    g_commandline  = true;

    ssdata_t ssdata;
    memset(&ssdata, 0, sizeof(ssdata));
    sfen_to_ssdata((char *)sfen, &ssdata);
    initialize_sdata(&g_sdata, &ssdata);

    if (is_sdata_illegal(&g_sdata)) {
        out->verdict = -1;
        mlist_free_stack();
        mvlist_free_stack();
        return;
    }

    tdata_t tdata;
    memset(&tdata, 0, sizeof(tdata));
    bn_search(&g_sdata, &tdata, g_tbase);

    out->nodes      = g_tsearchinf.nodes;
    out->tt_entries = g_tbase ? g_tbase->num : 0;
    out->redundant  = g_redundant ? 1u : 0u;

    if (tdata.pn == 0) {
        out->verdict = 1;
        out->plies   = (int32_t)tdata.sh;
        size_t off = 0;
        uint32_t cnt = 0;
        for (int i = 0; i < TSUME_MAX_DEPTH; i++) {
            move_t mv = g_tsearchinf.mvinf[i].move;
            if ((mv.prev_pos == 0 && mv.new_pos == 0) || MV_TORYO(mv) || MV_ACTION(mv)) {
                break;
            }
            char mvstr[16];
            memset(mvstr, 0, sizeof(mvstr));
            move_to_sfen(mvstr, mv);
            size_t len = strlen(mvstr);
            if (len == 0 || off + len + 2 >= sizeof(out->pv_buf)) {
                break;
            }
            if (cnt > 0) {
                out->pv_buf[off++] = ' ';
            }
            memcpy(out->pv_buf + off, mvstr, len);
            off += len;
            cnt++;
        }
        out->pv_buf[off] = '\0';
        out->pv_len = cnt;
    } else if (tdata.dn == 0) {
        out->verdict = 2;
        out->plies   = 0;
    } else {
        out->verdict = 0;
        out->plies   = 0;
    }

    mlist_free_stack();
    mvlist_free_stack();
}

/* Read-only lookup into `tbase` for a proven mate (`pn == 0`) at `sdata` for attacker `tn`. */
static bool sh_ffi_tbase_is_proven(
    const sdata_t *sdata,
    turn_t tn,
    const tbase_t *tbase,
    uint16_t *out_sh
) {
    if (!tbase) return false;
    uint64_t address = HASH_FUNC(S_ZKEY(sdata), tbase);
    zfolder_t *zf = *(tbase->table + address);
    while (zf) {
        if (zf->zkey == S_ZKEY(sdata)) break;
        zf = zf->next;
    }
    if (!zf) return false;

    mkey_t mkey;
    tn ? MKEY_COPY(mkey, S_GMKEY(sdata)) : MKEY_COPY(mkey, S_SMKEY(sdata));
    bool found = false;
    uint16_t best_sh = 0xFFFF;
    mcard_t *mc = zf->mcard;
    while (mc) {
        unsigned int cmp = MKEY_COMPARE(mkey, mc->mkey);
        if ((cmp == MKEY_EQUAL || cmp == MKEY_SUPER) && mc->tlist && mc->tlist->tdata.pn == 0) {
            if (!found || mc->tlist->tdata.sh < best_sh) {
                found = true;
                best_sh = mc->tlist->tdata.sh;
            }
        }
        mc = mc->next;
    }
    if (found && out_sh) {
        *out_sh = best_sh;
    }
    return found;
}

typedef struct {
    move_t   mv;
    uint16_t sh;
} sh_cand_t;

/*
 * Phase SH-4 helper: query `g_tbase` (retained after `sh_ffi_solve`) at an
 * attacker-to-move (OR) position given by `sfen`. Writes space-separated USI
 * checking moves whose child position is proven (`pn == 0`) in `g_tbase`,
 * ordered by shortest `sh` first, into `out_moves_buf`. Strictly read-only on
 * `g_tbase`. Returns the number of moves written.
 */
int32_t sh_ffi_query_or_proof_moves(
    const char *sfen,
    char *out_moves_buf,
    uint32_t out_buf_size
) {
    if (!g_tbase || !sfen || !out_moves_buf || out_buf_size == 0) {
        return 0;
    }
    out_moves_buf[0] = '\0';

    ssdata_t ssdata;
    sdata_t  sdata;
    memset(&ssdata, 0, sizeof(ssdata));
    memset(&sdata, 0, sizeof(sdata));
    sfen_to_ssdata((char *)sfen, &ssdata);
    initialize_sdata(&sdata, &ssdata);
    if (is_sdata_illegal(&sdata)) {
        return 0;
    }

    turn_t tn = S_TURN(&sdata);
    mvlist_t *list = generate_check(&sdata, g_tbase);
    if (!list) {
        return 0;
    }

    sh_cand_t cands[256];
    int n_cands = 0;

    sdata_t sbuf;
    memcpy(&sbuf, &sdata, sizeof(sdata_t));
    mvlist_t *tmp = list;
    while (tmp) {
        sdata_key_forward(&sbuf, tmp->mlist->move);
        uint16_t sh = 0xFFFF;
        if (sh_ffi_tbase_is_proven(&sbuf, tn, g_tbase, &sh) && n_cands < 256) {
            cands[n_cands].mv = tmp->mlist->move;
            cands[n_cands].sh = sh;
            n_cands++;
        }
        tmp = tmp->next;
        if (!tmp) break;
        S_COUNT(&sbuf)--;
        S_ZKEY(&sbuf) = S_ZKEY(&sdata);
        S_TURN(&sbuf) = S_TURN(&sdata);
        memcpy(&(sbuf.core.mkey), &(sdata.core.mkey), sizeof(mkey_t) * 2);
    }
    mvlist_free(list);

    /* Insertion sort by `sh` ascending so shortest proofs are tried first. */
    for (int i = 1; i < n_cands; i++) {
        sh_cand_t key = cands[i];
        int j = i - 1;
        while (j >= 0 && cands[j].sh > key.sh) {
            cands[j + 1] = cands[j];
            j--;
        }
        cands[j + 1] = key;
    }

    size_t off = 0;
    int32_t written = 0;
    for (int i = 0; i < n_cands; i++) {
        char mvstr[16];
        memset(mvstr, 0, sizeof(mvstr));
        move_to_sfen(mvstr, cands[i].mv);
        size_t len = strlen(mvstr);
        if (len == 0 || off + len + 2 >= (size_t)out_buf_size) {
            break;
        }
        if (written > 0) {
            out_moves_buf[off++] = ' ';
        }
        memcpy(out_moves_buf + off, mvstr, len);
        off += len;
        written++;
    }
    out_moves_buf[off] = '\0';
    return written;
}
