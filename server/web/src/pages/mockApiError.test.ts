import { describe, expect, it } from "vitest";
import src from "./Mocks.tsx?raw";

// #578: the API field's error names what is missing; its placeholder says what to do. They are different strings.
describe("New mock server: API field", () => {
  it("errors with 'Pick the API to mock' and keeps the placeholder 'Pick an API'", () => {
    expect(src).toContain('message: "Pick the API to mock"');
    expect(src).toContain('<Select placeholder="Pick an API"');
    expect(src).not.toContain('message: "Pick an API"');
  });
});
