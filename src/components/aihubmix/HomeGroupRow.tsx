import type { ComponentProps, ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Ellipsis, RefreshCw, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { HomeImageModelSelect } from "./HomeImageModelSelect";

interface HomeGroupRowProps {
  name: string;
  icon: ReactNode;
  activeLabel?: string;
  connection?: "connected" | "direct" | "disconnected" | "unknown";
  status: string;
  needsVerification?: boolean;
  modelSettings?: ComponentProps<typeof HomeImageModelSelect>;
  busy: boolean;
  onReapply?: () => void;
  onRemove?: () => void;
  children: ReactNode;
}

export function HomeGroupRow({
  name,
  icon,
  activeLabel,
  connection,
  status,
  needsVerification,
  modelSettings,
  busy,
  onReapply,
  onRemove,
  children,
}: HomeGroupRowProps) {
  const { t } = useTranslation();
  // Only remove the product prefix added by tools.rs. Keep the entire group
  // name, including any custom tier, region or subscription suffix.
  const title = name.replace(/^AIHubMix\s*·\s*/, "") || name;
  return (
    <article
      className="aihub-group-row"
      data-active={activeLabel ? "" : undefined}
    >
      <div className="aihub-group-summary">
        {icon}
        <div className="aihub-group-info min-w-0 flex-1">
          <h3
            className="truncate text-section font-semibold text-fg-1"
            title={name}
          >
            {title}
          </h3>
          {modelSettings && <HomeImageModelSelect {...modelSettings} />}
          {(!modelSettings || needsVerification) && (
            <p className="mt-0.5 text-caption text-fg-3">{status}</p>
          )}
        </div>
        <div className="aihub-group-actions">
          {activeLabel && (
            <span
              className="aihub-active-group text-caption font-medium"
              data-connection={connection}
              title={
                connection === "connected" ? t("simple.localOnly") : undefined
              }
            >
              {activeLabel}
            </span>
          )}
          {children}
          {(onRemove || onReapply) && (
            <DropdownMenu>
              <DropdownMenuTrigger asChild disabled={busy}>
                <Button
                  type="button"
                  size="icon"
                  variant="ghost"
                  disabled={busy}
                  aria-label={t("simple.more", { name })}
                >
                  <Ellipsis className="h-4 w-4" aria-hidden="true" />
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="end">
                {onReapply && (
                  <DropdownMenuItem
                    onSelect={onReapply}
                    aria-label={t("simple.reapplyNamed", { name })}
                  >
                    <RefreshCw aria-hidden="true" className="me-2 h-4 w-4" />
                    {t("simple.reapply")}
                  </DropdownMenuItem>
                )}
                {onRemove && (
                  <DropdownMenuItem
                    onSelect={onRemove}
                    className="text-danger-text"
                    aria-label={t("simple.removeNamed", { name })}
                  >
                    <Trash2 aria-hidden="true" className="me-2 h-4 w-4" />
                    {t("simple.remove")}
                  </DropdownMenuItem>
                )}
              </DropdownMenuContent>
            </DropdownMenu>
          )}
        </div>
      </div>
    </article>
  );
}
