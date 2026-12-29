import { useState } from "react";

import { since, type Standing, type Until } from "@/api";
import { Avatar } from "@/components/avatar";
import {
  Autocomplete,
  AutocompleteContent,
  AutocompleteInput,
  AutocompleteItem,
} from "@/components/ui/autocomplete";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { liftedBy, useHold, waitingFor } from "@/lib/holds";

const kinds: Record<Until["kind"], { label: string; placeholder: string }> = {
  version: { label: "a version is tagged", placeholder: "0.6.0" },
  pull: { label: "a pull request closes", placeholder: "784" },
  reply: { label: "a person replies", placeholder: "login" },
};

/** The hold on a pull request, or the form that places one. */
export function Hold({
  owner,
  name,
  standing,
  people,
}: {
  owner: string;
  name: string;
  standing: Standing;
  /** Logins to suggest when waiting for a reply. */
  people: string[];
}) {
  const { place, clear } = useHold(owner, name, standing.number);
  const [placing, setPlacing] = useState(false);
  const { hold } = standing;

  if (hold) {
    const lifted = liftedBy(hold);
    return (
      <div className="flex items-center justify-between gap-4">
        <p className="text-[13px] text-foreground">
          {lifted ?? `On hold ${waitingFor(hold.until)}`}
          <span className="text-muted-foreground">
            {lifted
              ? `, which ended the hold ${waitingFor(hold.until)}`
              : `, placed ${since(hold.placed_at)} ago`}
          </span>
        </p>
        <span className="flex shrink-0 items-center gap-2">
          <Problem error={clear.error} />
          <Button
            size="xs"
            variant="outline"
            disabled={clear.isPending}
            onClick={() => clear.mutate()}
          >
            {lifted ? "Dismiss" : "Remove hold"}
          </Button>
        </span>
      </div>
    );
  }

  if (!placing) {
    return (
      <Button size="xs" variant="outline" onClick={() => setPlacing(true)}>
        Hold
      </Button>
    );
  }

  return (
    <PlaceHold
      people={people}
      pending={place.isPending}
      error={place.error}
      onPlace={(until) =>
        place.mutate(until, { onSuccess: () => setPlacing(false) })
      }
      onCancel={() => {
        place.reset();
        setPlacing(false);
      }}
    />
  );
}

function PlaceHold({
  people,
  pending,
  error,
  onPlace,
  onCancel,
}: {
  people: string[];
  pending: boolean;
  error: Error | null;
  onPlace: (until: Until) => void;
  onCancel: () => void;
}) {
  const [kind, setKind] = useState<Until["kind"]>("version");
  const [value, setValue] = useState("");
  const until = condition(kind, value.trim());
  const field = {
    autoFocus: true,
    className: "h-7 w-48 font-mono text-xs md:text-xs",
    "aria-label": kinds[kind].label,
    placeholder: kinds[kind].placeholder,
  };

  return (
    <form
      className="flex flex-wrap items-center gap-2 text-[13px]"
      onSubmit={(event) => {
        event.preventDefault();
        if (until) onPlace(until);
      }}
    >
      <label htmlFor="hold-kind" className="text-foreground">
        Hold until
      </label>
      <Select
        items={Object.entries(kinds).map(([each, { label }]) => ({
          value: each,
          label,
        }))}
        value={kind}
        onValueChange={(next) => {
          setKind(next as Until["kind"]);
          setValue("");
        }}
      >
        <SelectTrigger id="hold-kind" size="sm" className="w-48 text-[13px]">
          <SelectValue />
        </SelectTrigger>
        <SelectContent alignItemWithTrigger={false} align="start">
          <SelectGroup>
            {Object.entries(kinds).map(([each, { label }]) => (
              <SelectItem key={each} value={each} className="text-[13px]">
                {label}
              </SelectItem>
            ))}
          </SelectGroup>
        </SelectContent>
      </Select>
      {kind === "reply" ? (
        <Autocomplete
          items={people}
          value={value}
          onValueChange={setValue}
          openOnInputClick
        >
          <AutocompleteInput {...field} />
          <AutocompleteContent>
            {(login: string) => (
              <AutocompleteItem
                key={login}
                value={login}
                className="font-mono text-xs"
              >
                <Avatar login={login} size={16} />
                <span className="truncate">{login}</span>
              </AutocompleteItem>
            )}
          </AutocompleteContent>
        </Autocomplete>
      ) : (
        <Input
          {...field}
          value={value}
          onChange={(event) => setValue(event.target.value)}
        />
      )}
      <Button type="submit" size="sm" disabled={!until || pending}>
        Hold
      </Button>
      <Button type="button" size="sm" variant="ghost" onClick={onCancel}>
        Cancel
      </Button>
      <Problem error={error} />
    </form>
  );
}

/** The condition typed so far, or `null` while it is incomplete. */
function condition(kind: Until["kind"], value: string): Until | null {
  if (value === "") return null;
  switch (kind) {
    case "version":
      return { kind, version: value };
    case "pull": {
      const number = Number(value.replace(/^#/, ""));
      return Number.isInteger(number) && number > 0 ? { kind, number } : null;
    }
    case "reply":
      return { kind, login: value.replace(/^@/, "") };
  }
}

function Problem({ error }: { error: Error | null }) {
  if (!error) return null;
  return (
    <span role="alert" className="text-xs text-destructive">
      {error.message}
    </span>
  );
}
