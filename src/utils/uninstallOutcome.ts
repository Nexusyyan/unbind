import type { Dict } from "../i18n";
import type { UninstallExecutionResult, UninstallOutcome } from "../types";

export type BatchQueueItemStatus =
  | "pending"
  | "running"
  | "done"
  | "rebootRequired"
  | "cancelled"
  | "stillRunning"
  | "error";

export interface UninstallOutcomeNotice {
  tone: "warning" | "danger";
  title: string;
  detail: string;
}

/**
 * Shared backend-outcome guard used by both single-app and batch uninstall wizards.
 * Only Succeeded and RebootRequired permit automatic leftover scanning.
 */
export function shouldScanLeftoversAfterUninstall(res: UninstallExecutionResult): boolean {
  if (!res.canScanLeftovers) {
    return false;
  }
  return res.outcome === "succeeded" || res.outcome === "rebootRequired";
}

export function mapUninstallOutcomeToBatchStatus(
  res: UninstallExecutionResult,
): Exclude<BatchQueueItemStatus, "pending" | "running"> {
  const outcome: UninstallOutcome = res.outcome;
  switch (outcome) {
    case "succeeded":
      return "done";
    case "rebootRequired":
      return "rebootRequired";
    case "cancelled":
      return "cancelled";
    case "stillRunning":
      return "stillRunning";
    case "failed":
    default:
      return "error";
  }
}

export function isBatchStatusCompleted(status: BatchQueueItemStatus): boolean {
  return status === "done" || status === "rebootRequired";
}

export function formatUninstallOutcomeNotice(
  res: UninstallExecutionResult,
  dict: Dict,
): UninstallOutcomeNotice | null {
  switch (res.outcome) {
    case "succeeded":
      return null;
    case "rebootRequired":
      return {
        tone: "warning",
        title: dict.wizard.outcomeRebootTitle,
        detail: `${dict.wizard.outcomeRebootDesc} (${res.message})`,
      };
    case "cancelled":
      return {
        tone: "warning",
        title: dict.wizard.outcomeCancelledTitle,
        detail: `${dict.wizard.outcomeCancelledDesc} (${res.message})`,
      };
    case "stillRunning":
      return {
        tone: "warning",
        title: dict.wizard.outcomeStillRunningTitle,
        detail: `${dict.wizard.outcomeStillRunningDesc} (${res.message})`,
      };
    case "failed":
    default:
      return {
        tone: "danger",
        title: dict.wizard.outcomeFailedTitle,
        detail: `${dict.wizard.outcomeFailedDesc} (${res.message})`,
      };
  }
}
