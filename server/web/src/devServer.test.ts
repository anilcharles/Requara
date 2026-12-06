import { describe, expect, it } from "vitest";
import { devServerSettings } from "./devServer";

describe("devServerSettings", () => {
  it("keeps port 5173 and the server on :8080 when nothing is set", () => {
    expect(devServerSettings({})).toEqual({ port: 5173, backend: "http://localhost:8080" });
    expect(devServerSettings({ REQUARA_WEB_PORT: "", REQUARA_API_URL: " " })).toEqual({ port: 5173, backend: "http://localhost:8080" });
  });

  it("takes the port from REQUARA_WEB_PORT", () => {
    expect(devServerSettings({ REQUARA_WEB_PORT: "5176" }).port).toBe(5176);
  });

  it("takes the server from REQUARA_API_URL, without a trailing slash or path", () => {
    expect(devServerSettings({ REQUARA_API_URL: "http://localhost:8090/" }).backend).toBe("http://localhost:8090");
    expect(devServerSettings({ REQUARA_API_URL: "http://127.0.0.1:18080" }).backend).toBe("http://127.0.0.1:18080");
  });

  it("refuses a port that is not one", () => {
    for (const bad of ["abc", "0", "70000", "5173.5"]) {
      expect(() => devServerSettings({ REQUARA_WEB_PORT: bad })).toThrow(/REQUARA_WEB_PORT must be a port number/);
    }
  });

  it("refuses a server address that is not http(s)", () => {
    for (const bad of ["localhost:8090", "8090", "ftp://localhost:8090"]) {
      expect(() => devServerSettings({ REQUARA_API_URL: bad })).toThrow(/REQUARA_API_URL must be an http\(s\) address/);
    }
  });
});
