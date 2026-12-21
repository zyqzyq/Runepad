import { useEffect, useState } from "react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { useCloseTab } from "@/hooks/useCloseTab";
import { useFileActions } from "@/hooks/useFileActions";
import { toastErrorMessage, useI18n } from "@/i18n";
import { usePermissionSaveStore } from "@/stores/permissionSaveStore";
import { useSettingsStore } from "@/stores/settingsStore";
import { useTabStore } from "@/stores/tabStore";

export function PermissionSaveHost(): JSX.Element {
  const request = usePermissionSaveStore((state) => state.request);
  const clearRequest = usePermissionSaveStore((state) => state.clearRequest);
  const tabs = useTabStore((state) => state.tabs);
  const locale = useSettingsStore((state) => state.locale);
  const { t } = useI18n();
  const { closeTransferredTab } = useCloseTab();
  const { reopenTabAsAdministrator } = useFileActions();
  const [launching, setLaunching] = useState(false);
  const tab = request
    ? tabs.find((candidate) => candidate.id === request.tabId)
    : undefined;

  useEffect(() => {
    if (request && !tab) clearRequest();
  }, [clearRequest, request, tab]);

  const handleConfirm = async (): Promise<void> => {
    if (!request || launching) return;
    setLaunching(true);
    try {
      const opened = await reopenTabAsAdministrator(
        request.tabId,
        request.path,
      );
      if (!opened || usePermissionSaveStore.getState().request !== request) return;
      clearRequest();
      closeTransferredTab(request.tabId);
      toast.success(
        t("toast.elevatedOpened", { filename: tab?.filename ?? "" }),
      );
    } catch (error) {
      toast.error(toastErrorMessage(error));
    } finally {
      setLaunching(false);
    }
  };

  return (
    <Dialog
      open={request !== null && tab !== undefined}
      onOpenChange={(open) => {
        if (!open && !launching) clearRequest();
      }}
    >
      <DialogContent key={locale} showCloseButton={false}>
        <DialogHeader>
          <DialogTitle>{t("permissionSave.title")}</DialogTitle>
          <DialogDescription>
            {t("permissionSave.description", {
              filename: tab?.filename ?? "",
            })}
          </DialogDescription>
        </DialogHeader>
        <DialogFooter>
          <Button
            type="button"
            variant="outline"
            disabled={launching}
            onClick={clearRequest}
          >
            {t("permissionSave.cancel")}
          </Button>
          <Button
            type="button"
            disabled={launching}
            onClick={() => void handleConfirm()}
          >
            {launching
              ? t("permissionSave.launching")
              : t("permissionSave.confirm")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
