import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Table } from "./kit";

type Row = { id: string; header?: string; a: string; b: string; c: string };

describe("Table cell merging", () => {
  it("hides cells whose onCell returns colSpan 0 and spans the first cell", () => {
    const rows: Row[] = [
      { id: "h", header: "Today", a: "copy-a", b: "copy-b", c: "copy-c" },
      { id: "1", a: "a1", b: "b1", c: "c1" },
    ];
    const hide = (r: Row) => (r.header ? { colSpan: 0 } : {});
    const { container } = render(
      <Table<Row>
        rowKey="id"
        dataSource={rows}
        pagination={false}
        showHeader={false}
        columns={[
          { render: (_, r) => r.header ?? r.a, onCell: (r) => (r.header ? { colSpan: 3 } : {}) },
          { dataIndex: "b", onCell: hide },
          { dataIndex: "c", onCell: hide },
        ]}
      />,
    );
    const trs = container.querySelectorAll("tbody tr");
    const header = trs[0].querySelectorAll("td");
    expect(header).toHaveLength(1);
    expect(header[0].getAttribute("colspan")).toBe("3");
    expect(header[0].textContent).toBe("Today");
    expect(trs[0].textContent).not.toContain("copy");
    expect(trs[1].querySelectorAll("td")).toHaveLength(3);
    expect(trs[1].querySelector("td")?.hasAttribute("colspan")).toBe(false);
  });
});
