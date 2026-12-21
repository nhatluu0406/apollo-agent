// Number and size formatting in the selected language.

import { language } from "./i18n.js";

/** `1536` as "1.5 KB". */
export function sizeText(bytes) {
  const locale = language() === "vi" ? "vi-VN" : "en-US";
  const units = [["byte", 1], ["kilobyte", 1024], ["megabyte", 1024 * 1024], ["gigabyte", 1024 * 1024 * 1024]];
  const [unit, size] = units.findLast(([, step]) => bytes >= step) ?? units[0];
  return new Intl.NumberFormat(locale, { style: "unit", unit, unitDisplay: "short", maximumFractionDigits: 1 }).format(bytes / size);
}

/** An integer with the group separator of the language. */
export function countText(value) {
  return new Intl.NumberFormat(language() === "vi" ? "vi-VN" : "en-US").format(value);
}
