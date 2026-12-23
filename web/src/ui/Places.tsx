// A project's places, as iOS shows them: the sheet that picks one for a new agent, and the rows both that sheet and the project's settings list.
import { Check } from "lucide-react";
import { useState } from "react";
import { PROJECT_COLOR_NAMES, projectColor } from "../kit/colors";
import { store } from "../model/store";
import { HOST, placeDetail, placeGroups, placesOf, startsThere, statusThere } from "../kit/places";
import type { ProjectSession } from "../kit/support";
import type * as Wire from "../kit/wire";
import { Button, ComputerName, Dialog, cx, useDark, useProjectColor } from "./common";
import { usePlaceName } from "./picks";
import { NEW_AGENT_WORDS } from "../kit/newAgent";

/**
 * A place as the pickers list it: its name, Default, then where a sandbox is, its system and tags, and its checkout,
 * a clone, or, quietly, why it cannot be picked.
 */
export function PlaceRow({ place, project, isDefault, chosen, onPick, chats = false }: { place: Wire.ProjectPlace; project: string; isDefault: boolean; chosen: boolean; onPick: () => void; chats?: boolean }) {
  const nameOf = usePlaceName();
  const starts = startsThere(place, chats);
  const name = nameOf(place, project);
  // Hosts named alike differ at their ends.
  const on = place.kind === "sandbox" ? / on (\S+)$/.exec(name)?.[1] : undefined;
  const detail = placeDetail(place);
  return (
    <button type="button" role="option" aria-selected={chosen} className={cx("item place-row", chosen && "is-chosen")} disabled={!starts && !chosen} onClick={onPick}>
      <span className="item__body">
        <span className="item__line">
          <span className={cx("item__title", on && "place-row__on")}>
            {on ? name.slice(0, -on.length) : name}
            {on && <ComputerName name={on} />}
          </span>
          {isDefault && <span className="place-row__default">Default</span>}
        </span>
        <span className="item__sub is-prose">
          {detail && <>{detail} · </>}
          <span className="place-row__status">{statusThere(place, chats)}</span>
        </span>
      </span>
      {chosen && <Check size={15} className="item__check" aria-hidden />}
    </button>
  );
}

/** A project's places in their groups: its hosts, then its sandboxes, named only where it has both. */
function PlaceRows({ project, lost, chosen, onPick, label }: { project: ProjectSession; lost?: Wire.ProjectPlace; chosen: string; onPick: (place: string) => void; label: string }) {
  const { hosts, sandboxes } = placeGroups([...placesOf(project), ...(lost ? [lost] : [])]);
  const both = hosts.length > 0 && sandboxes.length > 0;
  const group = (title: string, places: Wire.ProjectPlace[]) =>
    places.length > 0 && (
      <>
        {both && (
          <div className="place-list__group" role="presentation">
            {title}
          </div>
        )}
        <div className="rows" role="presentation">
          {places.map((place) => (
            <PlaceRow key={place.place} place={place} project={project.name} chats={!!project.chats} isDefault={place.place === project.defaultPlace} chosen={place.place === chosen} onPick={() => onPick(place.place)} />
          ))}
        </div>
      </>
    );
  return (
    <div className="place-list" role="listbox" aria-label={label}>
      {group("Hosts", hosts)}
      {group("Sandboxes", sandboxes)}
    </div>
  );
}

/** The project's places, its default first, for a new agent to start on; `lost`, one picked that is no longer among them. */
export function PlacePicker({ project, chosen, lost, onPick, onClose }: { project: ProjectSession; chosen: string; lost?: Wire.ProjectPlace; onPick: (place: string) => void; onClose: () => void }) {
  return (
    <Dialog title={`Start ${project.name} on`} onClose={onClose} closeLabel="Cancel" className="place-picker">
      <PlaceRows
        project={project}
        lost={lost}
        chosen={chosen}
        label="Places"
        onPick={(place) => {
          onPick(place);
          onClose();
        }}
      />
      {project.id && <p className="field__help">{NEW_AGENT_WORDS.default_place}</p>}
    </Dialog>
  );
}

/** A project's name, colour, and default place, as its record keeps them: every app shows the change at once. */
export function ProjectSettings({ project, onClose }: { project: ProjectSession; onClose: () => void }) {
  const listColor = useProjectColor(project.name);
  const dark = useDark();
  const [name, setName] = useState(project.name);
  const [color, setColor] = useState(listColor ?? project.color ?? 0);
  const [place, setPlace] = useState(project.defaultPlace ?? HOST);
  const [saving, setSaving] = useState(false);
  const chats = !!project.chats;
  const changed = (!chats && name.trim() !== project.name) || color !== (listColor ?? project.color ?? 0) || place !== project.defaultPlace;
  const save = async () => {
    setSaving(true);
    const ok = await store.setProject(project, { name: chats ? undefined : name, color, defaultPlace: place });
    setSaving(false);
    if (ok) onClose();
  };
  return (
    <Dialog
      title={chats ? project.name : "Project settings"}
      onClose={onClose}
      className="project-settings"
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" onClick={() => void save()} disabled={!changed || saving || (!chats && !name.trim())}>
            Save
          </Button>
        </>
      }
    >
      {!chats && (
        <label className="field">
          <span className="field__label">Name</span>
          <input value={name} onChange={(e) => setName(e.target.value)} aria-label="Project name" autoCapitalize="none" autoCorrect="off" spellCheck={false} autoComplete="off" />
        </label>
      )}
      <fieldset className="field project-settings__colors">
        <legend className="field__label">Color</legend>
        <div className="color-grid" role="radiogroup" aria-label="Color">
          {PROJECT_COLOR_NAMES.map((label, index) => (
            <button
              key={label}
              type="button"
              role="radio"
              aria-checked={index === color}
              aria-label={label}
              className="swatch-button"
              style={{ "--swatch": projectColor(index, dark) } as React.CSSProperties}
              onClick={() => setColor(index)}
            >
              {index === color && <Check size={14} strokeWidth={3} aria-hidden />}
            </button>
          ))}
        </div>
      </fieldset>
      {placesOf(project).length > 0 && (
        <fieldset className="field">
          <legend className="field__label">Default place</legend>
          {/* A sandbox made on a host becomes a project of its own: never where this one starts. */}
          <PlaceRows project={{ ...project, places: project.places?.filter((p) => !p.host || p.checkout) }} chosen={place} label="Default place" onPick={setPlace} />
          <p className="field__help">New agents start here unless you pick another place.</p>
        </fieldset>
      )}
    </Dialog>
  );
}
