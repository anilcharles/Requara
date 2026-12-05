// Runs before every test file: a fresh DOM, storage and IndexedDB per test.
import "fake-indexeddb/auto";
import { cleanup } from "@testing-library/react";
import { IDBFactory } from "fake-indexeddb";
import { afterEach } from "vitest";

afterEach(() => {
  cleanup();
  localStorage.clear();
  // A new, empty database: tests never see each other's rows.
  globalThis.indexedDB = new IDBFactory();
});
