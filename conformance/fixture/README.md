# Platform conformance fixture

This is **test infrastructure**, not a product extension or a starter template. It is kept deliberately small and is not shipped with Workbench.

It exercises the generic extension platform contracts:

- `@rmt/workbench-ui` draft session → `api.snapshot(..., true)` → workbench dirty/close dialog;
- backend `surface.save` persisting the draft payload on close-save;
- `ctx.broadcast(data, view?)` updating the same page in multiple windows without overwriting local drafts;
- hidden commands that are callable by the bridge but absent from the palette.

It is installed only into temporary, isolated `RMT_WORKBENCH_HOME` directories by `conformance/e2e.mjs`.
