// What Design and Docs share: which API and endpoint the address names, and the words both use.
import { useEffect } from "react";
import { Navigate, useNavigate, useParams, useSearchParams } from "react-router-dom";
import { useCollections } from "../../shell/Layouts";
import { Alert, Button, Empty, Layout, Spin, Tag } from "../../ui/kit";
import { type DesignScreen, designPath } from "./path";

/** The API and endpoint last open in either screen: the More menu goes back to them. */
let last = { api: "", key: "" };

/** The API and endpoint in the address. */
export function useTarget() {
  const { id = "" } = useParams();
  const [params] = useSearchParams();
  const key = params.get("op") ?? "";
  useEffect(() => {
    if (id) last = { api: id, key };
  }, [id, key]);
  return { id, key, draft: params.get("source") === "draft" };
}

/** The screen without an API in the address: the last one open, else the first. */
export function PickApi({ screen }: { screen: DesignScreen }) {
  const cols = useCollections();
  const nav = useNavigate();
  if (cols.isError && !cols.data)
    return (
      <Layout.Content style={{ padding: "28px var(--rq-page-x)" }}>
        <Alert type="error" showIcon message="Couldn't load APIs" description={cols.error.message} action={<Button size="small" loading={cols.isFetching} onClick={() => cols.refetch()}>Try again</Button>} />
      </Layout.Content>
    );
  if (!cols.data) return <Spin style={{ margin: 40 }} />;
  const apis = cols.data.filter((c) => c.kind === "api");
  const again = apis.find((c) => c.id === last.api);
  if (again) return <Navigate replace to={designPath(screen, again.id, again.folders.some((f) => f.requests.some((r) => r.operationKey === last.key)) ? last.key : "")} />;
  if (apis.length) return <Navigate replace to={designPath(screen, apis[0].id)} />;
  return (
    <Layout.Content style={{ padding: "60px var(--rq-page-x)", textAlign: "center" }}>
      <Empty description="No APIs here yet" />
      <Button style={{ marginTop: 12 }} onClick={() => nav("/apis")}>
        Go to APIs
      </Button>
    </Layout.Content>
  );
}

/** "201" in green, "402" in amber, "500" (and "default") in red. */
export function CodeTag({ status }: { status: string }) {
  return (
    <Tag color={status.startsWith("2") ? "success" : status.startsWith("4") ? "warning" : "error"} style={{ marginRight: 0, flexShrink: 0 }}>
      <span className="rq-mono">{status}</span>
    </Tag>
  );
}
