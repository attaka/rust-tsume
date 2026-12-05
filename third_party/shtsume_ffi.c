/*
 * C FFI bridge to shtsume v1.2.7e (MIT License, Copyright (c) 2022-2025 Hkijin).
 * Exposes an in-process, reusable-TT entry point for rust-tsume's `sh-native` backend.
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
