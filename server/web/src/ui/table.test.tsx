import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Table } from "./kit";
import { TooltipProvider } from "./index";
import css from "./ui.css?raw";

// jsdom has no layout: these guard the class and the rule the 32 px rows depend on. The heights
// are measured in a browser (#465).
function rule(selector: string) {
  const at = css.indexOf(`${selector} {`);
  return at < 0 ? "" : css.slice(at, css.indexOf("}", at));
}

const columns = [{ title: "URL", dataIndex: "url" }];
const rows = [{ key: "1", url: "https://example.test" }];

describe("Table sizes", () => {
  it('size "md" is the spec table: 28 px header in 600, 32 px rows', () => {
    const { container } = render(<Table columns={columns} dataSource={rows} size="md" />);
    expect(container.querySelector("table")!.classList.contains("rq-table--md")).toBe(true);
    expect(screen.getByRole("columnheader", { name: "URL" })).toBeTruthy();
    expect(rule(".rq-table th")).toContain("height: 28px");
    expect(rule(".rq-table th")).toContain("font-weight: 600");
    expect(rule(".rq-table td")).toContain("height: 32px");
    expect(rule(".rq-table td")).toContain("padding: 0 12px");
  });

  it('Ant\'s old size "middle" keeps the default rows', () => {
    const { container } = render(<Table columns={columns} dataSource={rows} size="middle" />);
    expect(container.querySelector("table")!.className).toBe("rq-table");
  });
});

describe("Table column widths (#467)", () => {
  it("a column without a width gets no min-width", () => {
    render(<Table columns={columns} dataSource={rows} />);
    const th = screen.getByRole("columnheader", { name: "URL" }) as HTMLElement;
    expect(th.style.minWidth).toBe("");
  });

  it("a column with a width keeps it as its minimum", () => {
    render(<Table columns={[{ title: "Name", dataIndex: "url", width: 140 }]} dataSource={rows} />);
    const th = screen.getByRole("columnheader", { name: "Name" }) as HTMLElement;
    expect(th.style.minWidth).toBe("140px");
    expect(th.style.width).toBe("140px");
  });

  it("minWidth sets a floor without a fixed width", () => {
    render(<Table columns={[{ title: "Name", dataIndex: "url", minWidth: 160 }]} dataSource={rows} />);
    const th = screen.getByRole("columnheader", { name: "Name" }) as HTMLElement;
    expect(th.style.minWidth).toBe("160px");
    expect(th.style.width).toBe("");
  });

  it("cells stay on one line; ellipsis cells keep the full text in the cell, not a title (#595)", () => {
    const { container } = render(
      <TooltipProvider>
        <Table columns={[{ title: "URL", dataIndex: "url", ellipsis: true }, { title: "N", render: () => "x", tooltip: () => "full" }]} dataSource={rows} />
      </TooltipProvider>,
    );
    const [a, b] = Array.from(container.querySelectorAll("tbody td")) as HTMLElement[];
    expect(a.style.whiteSpace).toBe("nowrap");
    expect(a.style.textOverflow).toBe("ellipsis");
    // the text is in the DOM once; a title would announce it twice. jsdom has no layout, so the
    // cell is not cut here and is not focusable (the focus route is checked in Firefox).
    expect(a.title).toBe("");
    expect(a.textContent).toBe("https://example.test");
    expect(a.querySelector("div")?.hasAttribute("tabindex")).toBe(false);
    expect(a.classList.contains("rq-td-ellipsis")).toBe(true);
    expect(b.style.whiteSpace).toBe("nowrap");
    expect(b.title).toBe("full");
  });
});

// #627: a row that opens something is a tab stop and opens on Enter or Space.
describe("clickable rows", () => {
  const rows = [{ id: "a", name: "first" }];
  const columns = [{ title: "Name", dataIndex: "name" }];

  it("are tab stops and open on Enter or Space", () => {
    const opened: string[] = [];
    render(<Table rowKey="id" dataSource={rows} columns={columns} pagination={false} onRow={(r: any) => ({ onClick: () => opened.push(r.id) })} />);
    const tr = screen.getByText("first").closest("tr") as HTMLElement;
    expect(tr.getAttribute("tabindex")).toBe("0");
    fireEvent.keyDown(tr, { key: "Enter" });
    fireEvent.keyDown(tr, { key: " " });
    fireEvent.keyDown(tr, { key: "a" });
    expect(opened).toEqual(["a", "a"]);
  });

  it("rows without a click handler are not tab stops", () => {
    render(<Table rowKey="id" dataSource={rows} columns={columns} pagination={false} />);
    const tr = screen.getByText("first").closest("tr") as HTMLElement;
    expect(tr.hasAttribute("tabindex")).toBe(false);
  });
});
