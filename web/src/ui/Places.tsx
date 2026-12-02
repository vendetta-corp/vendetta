// A project's places, as iOS shows them: the new chat's line under its project, the sheet that
// picks another place, and the rows both that sheet and the project's settings list.
import { Box, Check, ChevronDown, Laptop, Monitor } from "lucide-react";
import { useState } from "react";
import { PROJECT_COLOR_NAMES, projectColor } from "../kit/colors";
import { store } from "../model/store";
import { HOST, isSandbox, placeChip, placeDetail, placeGroups, placeName, placeNote, placeTitle, placesOf, startsThere, statusThere } from "../kit/places";
import type { ProjectSession } from "../kit/support";
import type * as Wire from "../kit/wire";
import { Button, Dialog, cx, useDark, useProjectColor } from "./common";

/** A laptop for a Mac, a desktop for another computer, a box for a sandbox. */
const PlaceIcon = ({ place, size }: { place: Wire.ProjectPlace; size: number }) =>
  isSandbox(place) ? <Box size={size} aria-hidden /> : place.os === "macos" ? <Laptop size={size} aria-hidden /> : <Monitor size={size} aria-hidden />;

/**
 * Where the agent starts, under the project: its place, which opens the
 * project's places, and beside it what starting there does, or why it cannot.
 */
export function PlaceLine({ project, place, onOpen }: { project: ProjectSession; place: Wire.ProjectPlace; onOpen: () => void }) {
  const chats = !!project.chats;
  const refused = !startsThere(place, chats);
  const note = placeNote(place, project.name, chats);
  return (
    <div className="place-line">
      <button type="button" className="q-chip place-line__chip" onClick={onOpen} aria-haspopup="dialog" aria-label={`Place: ${placeTitle(place.place)}`}>
        <PlaceIcon place={place} size={13} />
        {placeChip(place, project.name)}
        <ChevronDown size={12} aria-hidden />
      </button>
      <span className={cx("place-line__note", refused && "is-refused")} role={refused ? "alert" : undefined}>
        {note}
      </span>
    </div>
  );
}

/**
 * A place as the pickers list it: its icon and name, Default, where a sandbox is, its system and tags, and its checkout,
 * a clone, or, quietly, why it cannot be picked.
 */
export function PlaceRow({ place, project, isDefault, chosen, onPick, chats = false }: { place: Wire.ProjectPlace; project: string; isDefault: boolean; chosen: boolean; onPick: () => void; chats?: boolean }) {
  const starts = startsThere(place, chats);
  const detail = placeDetail(place);
  return (
    <button type="button" role="option" aria-selected={chosen} className={cx("place-row", chosen && "is-chosen")} disabled={!starts && !chosen} onClick={onPick}>
      <span className="place-row__icon">
        <PlaceIcon place={place} size={18} />
      </span>
      <span className="place-row__text">
        <span className="place-row__name">
          {placeName(place, project)}
          {isDefault && <span className="place-row__default">Default</span>}
        </span>
        {detail && <span className="place-row__detail">{detail}</span>}
        <span className="place-row__status">{statusThere(place, chats)}</span>
      </span>
      {chosen && <Check size={18} className="place-row__check" aria-hidden />}
    </button>
  );
}

/** The project's places, its default first, for a new agent to start on. */
export function PlacePicker({ project, chosen, onPick, onClose }: { project: ProjectSession; chosen: string; onPick: (place: string) => void; onClose: () => void }) {
  return (
    <Dialog title={`Start ${project.name} on`} onClose={onClose} closeLabel="Cancel" className="place-picker">
      <div className="place-list" role="listbox" aria-label="Places">
        {(() => {
          const { computers, sandboxes } = placeGroups(placesOf(project));
          const row = (place: Wire.ProjectPlace) => (
            <PlaceRow
              key={place.place}
              place={place}
              project={project.name}
              chats={!!project.chats}
              isDefault={place.place === project.defaultPlace}
              chosen={place.place === chosen}
              onPick={() => {
                onPick(place.place);
                onClose();
              }}
            />
          );
          return sandboxes.length ? (
            <>
              <div className="place-list__group" role="presentation">
                Computers
              </div>
              {computers.map(row)}
              <div className="place-list__group" role="presentation">
                Sandboxes
              </div>
              {sandboxes.map(row)}
            </>
          ) : (
            computers.map(row)
          );
        })()}
      </div>
      <p className="muted small place-list__foot">Change the default in the project's settings.</p>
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
      closeLabel="Cancel"
      className="project-settings"
      footer={
        <Button variant="primary" onClick={() => void save()} disabled={!changed || saving || (!chats && !name.trim())}>
          Save
        </Button>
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
          <div className="place-list" role="listbox" aria-label="Default place">
            {placesOf(project).map((option) => (
              <PlaceRow key={option.place} place={option} project={project.name} chats={chats} isDefault={option.place === project.defaultPlace} chosen={option.place === place} onPick={() => setPlace(option.place)} />
            ))}
          </div>
          <p className="muted small place-list__foot">New agents start here unless you pick another place.</p>
        </fieldset>
      )}
    </Dialog>
  );
}
