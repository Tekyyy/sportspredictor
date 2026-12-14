import { useAtom } from "jotai";
import { modeAtom } from "../state/atoms";
import { saveMode, setHash } from "./mode";
import { hashForMode } from "./route";

/** The switch between the simple view and the Pro trading view, in both top bars. */
export function ProSwitch() {
  const [mode, setMode] = useAtom(modeAtom);
  const pro = mode === "pro";

  const toggle = () => {
    const next = pro ? "simple" : "pro";
    const hash = hashForMode(next, location.hash);
    saveMode(next);
    setMode(next);
    if (hash) setHash(hash);
  };

  return (
    <button
      type="button"
      className={pro ? "btn btn-ghost btn-sm photos-toggle on mode-switch" : "s-switch"}
      aria-pressed={pro}
      onClick={toggle}
      title={pro ? "Pro view is on: switch to the simple view" : "Switch to the Pro trading view"}
    >
      <span className={pro ? "photos-switch" : "s-switch__track"} aria-hidden="true">
        <i />
      </span>
      <span>Pro</span>
    </button>
  );
}
