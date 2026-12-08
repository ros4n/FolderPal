export interface ConfirmOptions {
  title: string;
  message?: string;
  confirmLabel?: string;
  cancelLabel?: string;
  tone?: "danger" | "normal";
}

interface Pending {
  options: ConfirmOptions;
  resolve: (ok: boolean) => void;
}

/** Holds the one confirmation currently awaiting an answer, if any. */
export const confirmState = $state<{ pending: Pending | null }>({ pending: null });

/** Replaces the Windows message box: resolves true when the user confirms. */
export function askConfirm(options: ConfirmOptions): Promise<boolean> {
  confirmState.pending?.resolve(false);
  return new Promise((resolve) => {
    confirmState.pending = { options, resolve };
  });
}

export function settleConfirm(ok: boolean) {
  const pending = confirmState.pending;
  if (!pending) return;
  confirmState.pending = null;
  pending.resolve(ok);
}
