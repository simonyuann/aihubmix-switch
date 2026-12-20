import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { Image as ImageIcon, LoaderCircle } from "lucide-react";
import { useQuery } from "@tanstack/react-query";
import { dispatch } from "@/lib/api/aihubmix";
import { Button } from "@/components/ui/button";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";

const gateway = "__gateway__";

function modelName(id: string, name?: string) {
  if (name && name !== id) return name;
  if (!id.startsWith("gpt-image-")) return id;
  return id
    .slice("gpt-image-".length)
    .replace(/-([a-z])/g, (_, c: string) => " " + c.toUpperCase());
}

export function HomeImageModelSelect({
  providerId,
  groupId,
  keyId,
  model,
  disabled,
  onChange,
}: {
  providerId: string;
  groupId: number;
  keyId?: number | null;
  model: string | null;
  disabled: boolean;
  onChange: (model: string | null) => void;
}) {
  const id = useId();
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const catalog = useQuery({
    queryKey: ["tool-image-models", providerId, keyId],
    queryFn: () =>
      dispatch<{ id: string; name: string }[]>("tool-image-models", {
        app: "codex",
        groupId,
        providerId,
      }),
    enabled: open || model !== null,
    networkMode: "always",
    staleTime: 60_000,
    retry: false,
  });
  const options = catalog.data ?? [];
  const selected = options.find((option) => option.id === model);
  const catalogReady = catalog.isSuccess && !catalog.isFetching;
  const unavailable = model !== null && catalogReady && !selected;

  return (
    <div className="aihub-image-field">
      <div className="flex min-w-0 items-center gap-1.5">
        <label
          htmlFor={id}
          className="inline-flex shrink-0 items-center gap-1.5 text-caption font-medium text-fg-2"
        >
          {catalog.isFetching ? (
            <LoaderCircle
              aria-hidden="true"
              className="animate-spin motion-reduce:animate-none"
              size={14}
            />
          ) : (
            <ImageIcon aria-hidden="true" size={14} />
          )}
          {t("simple.imageModel")}
        </label>
        <Select
          open={open}
          onOpenChange={(nextOpen) => {
            if (nextOpen) void catalog.refetch({ cancelRefetch: false });
            setOpen(nextOpen);
          }}
          value={model ?? gateway}
          disabled={disabled}
          onValueChange={(value) => onChange(value === gateway ? null : value)}
        >
          <SelectTrigger
            id={id}
            className="h-6 min-w-0 w-auto max-w-full gap-1 border-transparent bg-transparent px-1 text-caption text-fg-2 shadow-none hover:bg-subtle"
            title={model ? t("simple.imageHint") : undefined}
            aria-busy={catalog.isFetching}
          >
            <SelectValue>
              {model ? modelName(model, selected?.name) : t("simple.gateway")}
            </SelectValue>
          </SelectTrigger>
          <SelectContent>
            <SelectItem value={gateway}>
              {t("simple.gatewayDefault")}
            </SelectItem>
            {catalogReady &&
              options.map((option) => (
                <SelectItem key={option.id} value={option.id} title={option.id}>
                  {modelName(option.id, option.name)}
                </SelectItem>
              ))}
            {catalogReady && !options.length && (
              <p className="max-w-60 px-2 py-1 text-caption text-fg-3">
                {t("simple.gatewayOnly")}
              </p>
            )}
            {catalog.isFetching && (
              <p className="px-2 py-1 text-caption text-fg-3">
                {t("simple.loadingModels")}
              </p>
            )}
          </SelectContent>
        </Select>
      </div>
      {catalog.isError ? (
        <div className="mt-1 flex items-center gap-2 text-caption text-fg-3">
          <span role="alert">{t("simple.imageLoadError")}</span>
          <Button
            size="compact"
            variant="ghost"
            onClick={() => void catalog.refetch()}
          >
            {t("simple.retry")}
          </Button>
        </div>
      ) : unavailable ? (
        <p role="alert" className="mt-1 text-caption text-destructive">
          {t("simple.imageUnavailable")}
        </p>
      ) : null}
    </div>
  );
}
