import { create } from "zustand";

interface RuntimeStore {
  elevatedTargetPath: string | null;
  setElevatedTargetPath: (path: string) => void;
}

export const useRuntimeStore = create<RuntimeStore>((set) => ({
  elevatedTargetPath: null,
  setElevatedTargetPath: (path) => set({ elevatedTargetPath: path }),
}));
