import { ConfirmDialog } from "../flows/Dialog";
import type { PairedPhone } from "../protocol/PairedPhone";
import { useNow } from "../state/clock";
import type { PhoneStore } from "./store";
import { whichWords } from "./words";

const BODY = "It can no longer reach this device or any of your others. To use it again, scan a new code.";

/** Asks before a phone is removed, and says which one when another has the same name. */
export function RemovePhone(props: { phone: PairedPhone; store: PhoneStore; onClose(): void }) {
  const now = useNow();
  const phones = () => props.store.status()?.phones ?? [];
  const phone = () => phones().find((one) => one.id === props.phone.id) ?? props.phone;
  const hasNamesake = () => phones().some((one) => one.id !== phone().id && one.name === phone().name);
  const body = () => (hasNamesake() ? [whichWords(phone(), props.store.away(), now()), BODY] : BODY);
  return (
    <ConfirmDialog
      title={`Remove “${props.phone.name}”?`}
      body={body()}
      action="Remove"
      onConfirm={() => props.store.remove(props.phone.id)}
      onClose={props.onClose}
    />
  );
}
