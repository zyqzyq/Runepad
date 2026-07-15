import { create } from "zustand";

interface PermissionSaveRequest {
  tabId: string;
  path: string;
}

interface PermissionSaveStore {
  request: PermissionSaveRequest | null;
  requestElevatedEdit: (request: PermissionSaveRequest) => void;
  clearRequest: () => void;
}

export const usePermissionSaveStore = create<PermissionSaveStore>((set) => ({
  request: null,
  requestElevatedEdit: (request) => set({ request }),
  clearRequest: () => set({ request: null }),
}));
