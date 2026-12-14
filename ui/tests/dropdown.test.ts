import { test } from "node:test";
import { equal } from "node:assert/strict";
import { moveActive, typeahead } from "../src/components/dropdownNav.ts";

const SCHOOLS = ["All schools", "Alabama Crimson Tide", "Arizona Wildcats", "Auburn Tigers", "Baylor Bears", "Boston College Eagles"];

test("arrow keys step one option and stop at the ends", () => {
  equal(moveActive("ArrowDown", 0, 6), 1);
  equal(moveActive("ArrowDown", 5, 6), 5);
  equal(moveActive("ArrowUp", 3, 6), 2);
  equal(moveActive("ArrowUp", 0, 6), 0);
});

test("Home and End jump to the first and last option", () => {
  equal(moveActive("Home", 3, 6), 0);
  equal(moveActive("End", 1, 6), 5);
});

test("Page keys jump eight options and stop at the ends", () => {
  equal(moveActive("PageDown", 0, 20), 8);
  equal(moveActive("PageDown", 15, 20), 19);
  equal(moveActive("PageUp", 10, 20), 2);
  equal(moveActive("PageUp", 3, 20), 0);
});

test("other keys don't move", () => {
  equal(moveActive("Enter", 2, 6), null);
});

test("typing jumps to the first option that starts with the letters", () => {
  equal(typeahead(SCHOOLS, 0, "b"), 4);
  equal(typeahead(SCHOOLS, 0, "bo"), 5);
  equal(typeahead(SCHOOLS, 0, "AU"), 3);
});

test("pressing the same letter again cycles through its options", () => {
  equal(typeahead(SCHOOLS, 1, "a"), 2);
  equal(typeahead(SCHOOLS, 3, "a"), 0);
  equal(typeahead(SCHOOLS, 2, "aa"), 3);
});

test("no match keeps the current option", () => {
  equal(typeahead(SCHOOLS, 2, "z"), -1);
});
