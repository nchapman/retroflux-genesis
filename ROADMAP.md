# Roadmap

**L0 — starter (current).** Synthetic bar and tone only. No reference pin,
reviewed pilots or candidate parity yet. The [plan](PLAN.md) defines scope.

1. **Pin and prove the workflow.** Document build provenance, licensing and
   per-system modes. Review and freeze an SMS, GG and Genesis pilot, one at a
   time. Require all three offline handoffs and a known-mismatch check before
   scaling or implementing devices. Validate configured pins with
   `mise run doctor:public`.
2. **SMS vertical slice.** Define the load, timing, input, save and A/V contracts
   for all three profiles. Replace the fixture with SMS execution. Match the
   pilot from reset through its final frame and pass the lifecycle checks.
3. **GG adaptation.** Match the GG pilot and lifecycle checks. Rerun SMS to
   catch regressions in shared devices.
4. **Genesis integration.** Match the Genesis pilot and lifecycle checks.
   Verify both pad protocols, including six-button timeout and extra inputs.
   Rerun both eight-bit pilots through the same export.
5. **Full acceptance.** After the pilot gate, expand reviewed routes in small
   batches to 25 SMS, 25 GG and 50 Genesis games. Include save-capable titles.
   Keep a fast subset of the same locks for iteration. Run `mise run check`,
   `mise run build:export`, `mise run doctor` and `mise run verify`. Require
   every frozen case to match every agreed channel through the final frame,
   plus separate native/export and lifecycle passes. Missing coverage blocks
   completion.

Report candidate and reference revisions, build and lock digests, and matched,
differing and blocked counts per system. For each failure include the first
mismatch or blocker and a single-case replay command. Only then consider
separate coverage for exotic mappers and SMS FM; do not change baseline pins.
