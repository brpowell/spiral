import { cdAddedPayload } from "@/lib/toast/toastPayloads";
import { useBackgroundTasksStore } from "@/store/useBackgroundTasksStore";
import type { Track } from "@/types/track";

export function showCdAddedToast(tracks: Track[]): void {
  const payload = cdAddedPayload(tracks);
  if (!payload) return;
  useBackgroundTasksStore.getState().showToast(payload);
}
