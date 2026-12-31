/** The parts that the sections of the AI window share. */

import { useId, type ComponentProps, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Check, ChevronRight, Copy } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  isMcpClientId,
  MCP_CLIENT_IDS,
  type McpClientId,
} from "@/features/mcp/clientConfig";
import { cn } from "@/lib/utils";
import { presentClientLocation } from "./aiWindowPresenter";

/** The fade of a locked button. It starts late, so a copy that ends at once shows no flicker. */
const COPY_LOCK_CLASSES =
  "aria-disabled:opacity-50 aria-disabled:delay-150 motion-reduce:duration-0";

/**
 * A button that waits while a copy runs or the server changes. It then carries `aria-disabled` and not
 * `disabled`, because it has the focus after its own press. The controller ignores a press.
 */
export function LockableButton({
  isLocked,
  className,
  ...props
}: ComponentProps<typeof Button> & { isLocked: boolean }) {
  return (
    <Button
      {...props}
      aria-disabled={isLocked || undefined}
      className={cn(COPY_LOCK_CLASSES, className)}
    />
  );
}

/** A button whose icon is a check mark for a short time after its copy worked. */
export function CopyButton({
  isCopied,
  children,
  ...props
}: ComponentProps<typeof LockableButton> & { isCopied: boolean }) {
  return (
    <LockableButton {...props}>
      {isCopied ? <Check aria-hidden="true" /> : <Copy aria-hidden="true" />}
      {children}
    </LockableButton>
  );
}

/** The title of a section that opens and closes. Its `details` element needs the class `group`. */
export function DisclosureSummary({ children }: { children: ReactNode }) {
  return (
    <summary className="flex w-fit list-none items-center gap-1 rounded-sm text-muted-foreground focus-ring outline-none select-none hover:text-foreground [&::-webkit-details-marker]:hidden">
      <ChevronRight
        aria-hidden="true"
        className="size-3.5 transition-transform group-open:rotate-90 motion-reduce:transition-none"
      />
      {children}
    </summary>
  );
}

/** The menu of the AI tools. */
function ClientSelect({
  id,
  describedBy,
  client,
  isLocked,
  onSelect,
}: {
  id: string;
  describedBy: string;
  client: McpClientId;
  isLocked: boolean;
  onSelect: (client: McpClientId) => void;
}) {
  const { t } = useTranslation();
  return (
    <Select
      value={client}
      disabled={isLocked}
      onValueChange={(value) => {
        if (isMcpClientId(value)) {
          onSelect(value);
        }
      }}
    >
      <SelectTrigger
        id={id}
        size="sm"
        aria-describedby={describedBy}
        className="min-w-max flex-1 transition-[color,background-color,border-color,opacity] disabled:delay-150 motion-reduce:duration-0"
      >
        <SelectValue>{t(`aiWindow.clients.${client}`)}</SelectValue>
      </SelectTrigger>
      <SelectContent position="popper">
        {MCP_CLIENT_IDS.map((item) => (
          <SelectItem key={item} value={item}>
            {t(`aiWindow.clients.${item}`)}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}

/**
 * The row that selects the AI tool, with the button that copies its configuration, and the place of that
 * configuration below. Both ways of the manual setup have this row, and they show the same tool, because
 * the user connects one tool at a time.
 */
export function ClientRow({
  client,
  isLocked,
  onSelect,
  children,
}: {
  client: McpClientId;
  isLocked: boolean;
  onSelect: (client: McpClientId) => void;
  /** The copy button. */
  children: ReactNode;
}) {
  const { t } = useTranslation();
  const translate = t as (key: string, options?: Record<string, string>) => string;
  const clientId = useId();
  const locationId = useId();
  const location = presentClientLocation(client);
  return (
    <>
      <Row label={t("aiWindow.client")} htmlFor={clientId}>
        <ClientSelect
          id={clientId}
          describedBy={locationId}
          client={client}
          isLocked={isLocked}
          onSelect={onSelect}
        />
        {children}
      </Row>
      <p id={locationId} className="wrap-break-word text-muted-foreground select-text">
        {translate(location.key, location.values)}
      </p>
    </>
  );
}

/**
 * One row: a label of a fixed width, a value and its buttons. In a window that the user made much
 * narrower, the label is above the others. A button that does not fit goes to the next line, so no
 * value is cut.
 */
export function Row({
  label,
  labelId,
  htmlFor,
  children,
}: {
  label: string;
  /** The id of the label, for a button of the row that the label completes. */
  labelId?: string;
  /** The control that the label names, or undefined when the row shows a text. */
  htmlFor?: string;
  children: ReactNode;
}) {
  const className = "w-24 shrink-0 text-xs text-muted-foreground";
  return (
    <div className="flex items-center gap-2 max-[420px]:flex-col max-[420px]:items-stretch max-[420px]:gap-1">
      {htmlFor === undefined ? (
        <span id={labelId} className={className}>
          {label}
        </span>
      ) : (
        <label id={labelId} htmlFor={htmlFor} className={className}>
          {label}
        </label>
      )}
      <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2 max-[420px]:flex-none">
        {children}
      </div>
    </div>
  );
}
