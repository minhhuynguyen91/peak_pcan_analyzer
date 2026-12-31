# Live-Data Performance Validation

## Reproduce the M4 Ingest Microbenchmark

Run the ignored release benchmark with:

```sh
cargo test --release -- --ignored --nocapture
```

The benchmark performs five alternating legacy/current runs of 5,000 frames
each. Each run starts with 100 active signal bindings and a full 50,000-frame
trace ring. It measures panel ingest, trace-ring insertion, and the coalesced
dirty-flag operation, reporting the median per-run p95 and mean frame latency.

The legacy path emulates the previous `has_bound_signals` followed by
`update_from_frame` behavior: two value-cache lookups and signal-name clones
for bound messages. The current path uses the message-to-signal index and
decodes outside the value-cache lock. The numbers below are from a local
release run on 2026-12-31.

| Traffic | Legacy p95 | Current p95 | p95 change | Mean time / 1,000 frames (legacy → current) | Mean change |
| --- | ---: | ---: | ---: | ---: | ---: |
| Unbound messages | 208 ns | 167 ns | -19.7% | 0.169 ms → 0.149 ms | -11.8% |
| Bound messages | 542 ns | 375 ns | -30.8% | 0.482 ms → 0.345 ms | -28.4% |

These are focused ingest-path results, not full application CPU measurements.
Both traffic classes improved in this run; the bound path showed the larger
reduction.

## Full-Application Metrics

The M0 baseline numbers and the previously referenced benchmark/soak suite
were not present in the repository or available session history. No automated
UI harness exists for isolating trace, graph, panel, combined, or idle CPU.
Those comparisons remain unmeasured; the reduction targets are not verified.

| Scenario | M0 baseline | Current | Reduction | Target |
| --- | ---: | ---: | ---: | ---: |
| Trace-only live CPU / 1,000 frames | Not available | Not measured | Not available | — |
| Graph-only live CPU / 1,000 frames | Not available | Not measured | Not available | — |
| Panel-only live CPU / 1,000 frames (100 widgets) | Not available | Not measured | Not available | — |
| Combined live CPU / 1,000 frames | Not available | Not measured | Not available | ≥30% |
| Idle-running views | Not available | Not measured | Not available | ≥50% |

## Deterministic Checks

- The warm grouped-table repaint test verifies the metadata `Arc` is reused
  when trace generation and channel-filter revision are unchanged.
- A test-only trace-buffer counter verifies the same repaint does not trigger
  a full-buffer filter-index rebuild.
- Grouped-row order, filtering/search, eviction, clear, chronological display,
  detail-row mapping, and panel-binding behavior are covered by unit tests.
- `notify_view_data_changed()` is called after trace, panel, and trace-UI
  mutation locks have been released.

No live-scroll contention measurement was collected. The trace mutex remains
held during table rendering; snapshotting visible rows should be considered
only if a representative high-rate soak demonstrates contention.
