import { Icon } from "../ui/Icon";
import { createPassPages } from "./passPages";
import type { PageSound } from "./shell";
import "./Volume.css";

const STEP = 5;

export const isSilent = ({ muted, volume }: PageSound) => muted || volume === 0;
/** What a press on the speaker makes of it. One turned all the way down comes back whole. */
export const toggled = (sound: PageSound): PageSound =>
  isSilent(sound) ? { muted: false, volume: sound.volume || 100 } : { ...sound, muted: true };

/** A speaker that mutes, and how loud the page is beside it. */
export function Volume(props: { sound: PageSound; inMenu?: boolean; disabled?: boolean; onChange(sound: PageSound): void }) {
  const passPages = createPassPages();
  const set = (volume: number) => props.onChange({ muted: false, volume: Math.max(0, Math.min(100, volume)) });
  const onKeyDown = (event: KeyboardEvent) => {
    const by = event.key === "ArrowRight" ? STEP : event.key === "ArrowLeft" ? -STEP : undefined;
    if (by === undefined || props.disabled) return;
    event.preventDefault();
    set(props.sound.volume + by);
  };
  return (
    <div class="volume in-row" classList={{ "volume-silent": isSilent(props.sound) }} role="group" aria-label="Sound" onKeyDown={onKeyDown}>
      <button
        type="button"
        class="volume-speaker round"
        role={props.inMenu ? "menuitem" : undefined}
        tabindex={props.inMenu ? "-1" : undefined}
        aria-label={isSilent(props.sound) ? "Unmute" : "Mute"}
        title={isSilent(props.sound) ? "Unmute" : "Mute"}
        disabled={props.disabled}
        onClick={() => props.onChange(toggled(props.sound))}
      >
        <Icon name={isSilent(props.sound) ? "muted" : "sound"} />
      </button>
      <input
        type="range"
        aria-label="Volume"
        tabindex={props.inMenu ? "-1" : undefined}
        min="0"
        max="100"
        step={STEP}
        value={props.sound.volume}
        style={{ "--at": `${props.sound.volume}%` }}
        disabled={props.disabled}
        onPointerDown={(event) => {
          event.currentTarget.setPointerCapture(event.pointerId);
          passPages(true);
        }}
        onLostPointerCapture={() => passPages(false)}
        onInput={(event) => set(event.currentTarget.valueAsNumber)}
      />
      <span class="volume-at">{props.sound.muted ? "Muted" : `${props.sound.volume} %`}</span>
    </div>
  );
}
