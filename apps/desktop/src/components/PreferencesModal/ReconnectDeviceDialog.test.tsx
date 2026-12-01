import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ReconnectCode } from "@/types/libraryHost";
import { ReconnectDeviceDialog } from "./ReconnectDeviceDialog";

const tauri = vi.hoisted(() => ({
  getReconnectCode: vi.fn(),
}));

vi.mock("@/lib/tauri", () => tauri);

function code(host = "192.168.1.20"): ReconnectCode {
  return {
    uri: `spiral://reconnect?v=1&host=${host}&port=47474&pin=cGlu`,
    qr: {
      size: 21,
      modules: Array.from({ length: 21 * 21 }, (_, i) => i === 0 || i === 440),
    },
  };
}

describe("ReconnectDeviceDialog", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("shows the host's reconnect code, which pairs nothing", async () => {
    tauri.getReconnectCode.mockResolvedValue(code());
    const onClose = vi.fn();
    render(<ReconnectDeviceDialog open onClose={onClose} hostKey="a" />);

    expect(
      await screen.findByRole("img", { name: "Reconnect code" }),
    ).toBeInTheDocument();
    expect(screen.getByText(/can't pair a new device/)).toBeInTheDocument();
    // Development builds show the link the code holds.
    expect(screen.getByText(code().uri)).toBeInTheDocument();
    expect(tauri.getReconnectCode).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(onClose).toHaveBeenCalled();
  });

  it("fetches the code again when the host's addresses change", async () => {
    tauri.getReconnectCode.mockResolvedValueOnce(code());
    const { rerender } = render(
      <ReconnectDeviceDialog open onClose={() => {}} hostKey="a" />,
    );
    expect(await screen.findByText(code().uri)).toBeInTheDocument();

    tauri.getReconnectCode.mockResolvedValueOnce(code("10.0.0.5"));
    rerender(<ReconnectDeviceDialog open onClose={() => {}} hostKey="b" />);
    expect(await screen.findByText(code("10.0.0.5").uri)).toBeInTheDocument();
    expect(tauri.getReconnectCode).toHaveBeenCalledTimes(2);
  });

  it("says why there is no code", async () => {
    tauri.getReconnectCode.mockRejectedValue({ kind: "noAddresses" });
    render(<ReconnectDeviceDialog open onClose={() => {}} hostKey="a" />);
    expect(
      await screen.findByText(/no network connection a device could reach/),
    ).toBeInTheDocument();
  });

  it("asks for nothing while closed", () => {
    render(
      <ReconnectDeviceDialog open={false} onClose={() => {}} hostKey="a" />,
    );
    expect(tauri.getReconnectCode).not.toHaveBeenCalled();
  });
});
