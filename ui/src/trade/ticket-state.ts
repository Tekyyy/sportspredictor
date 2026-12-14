import { atom } from "jotai";
import type { Side } from "../api/types";

/** set by clicking a book level; the ticket switches to a limit order at it */
export const ticketPriceAtom = atom<string | null>(null);
/** set by quick "Long / Short" buttons elsewhere in the app */
export const ticketSideAtom = atom<Side>("buy");
