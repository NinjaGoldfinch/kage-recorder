# 0014. A rank is captured, never recomputed, and LP is stored as a value

Status: accepted

Origin: the old design guide, §3.1, at the base commit; ninja-recorder#149, ninja-recorder#164.

## Context

The client reports only the rank held now. The end-of-game block carries no LP field, and both ranked endpoints answer with current state.

## Decision

A rank is true of a game only if it is read while the game is recent, so `match_summary::rank_still_describes` gates on time: the live patch passes it and a resume sweep two days later does not. The backfill never fills it. LP is stored as the value after the game (`lp_after`). A change is stored only when it was measured: the ladder is read when a game starts and again when the patch lands, so the interval holds exactly one game, and `lcu::ranked::lp_delta` refuses rather than guesses (different ladders, or a tier below Master with no readable division). A delta computed by subtracting readings taken at other times was rejected: it is wrong across a dodge, a remake, decay, a promotion series and a game played with the app closed. An endpoint that reports a change directly would beat the measurement.

## Consequences

- The ladder has two models for two questions: ordering needs no distances, and a delta converts through 400 LP a tier, running continuously into the apex.
- Migration 8 renamed a column off `gold_diff_est` for the same reason ([0019](0019-gold-curve-is-riots-number.md)).
