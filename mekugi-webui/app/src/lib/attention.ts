import type { ThreadPromptRequest } from "./transport";

export type Need = {
  requestId?: string | number;
  kind: "question" | "approval";
  label: string;
  detail?: string;
};

export type AttentionItem = Need & {
  key: string;
  title: string;
  machine: string;
  href: string;
};

export function promptNeed({ method, params }: ThreadPromptRequest): Need {
  switch (method) {
    case "item/tool/requestUserInput": {
      const first = params.questions[0];
      return {
        kind: "question",
        label: "Question",
        detail: first && !first.isSecret ? first.question : undefined,
      };
    }
    case "shellGuard/requestSecret":
      return {
        kind: "question",
        label: params.kind === "sudoPassword" ? "Sudo password" : "GPG passphrase",
      };
    case "shellGuard/requestApproval":
      return {
        kind: "approval",
        label: params.kind === "remoteWrite" ? "Remote write approval" : "Sudo approval",
      };
    case "item/commandExecution/requestApproval":
      return {
        kind: "approval",
        label: params.networkApprovalContext
          ? "Network access approval"
          : params.kind === "writeStdin"
            ? "Terminal input approval"
            : params.kind === "humanCommand"
              ? "One-time human approval"
              : "Command approval",
        detail: params.reason || params.networkApprovalContext?.host,
      };
    case "item/fileChange/requestApproval":
      return {
        kind: "approval",
        label: "File change approval",
        detail: params.reason || undefined,
      };
    case "mcpServer/elicitation/request":
      return { kind: "approval", label: "MCP approval", detail: params.serverName };
  }
}
