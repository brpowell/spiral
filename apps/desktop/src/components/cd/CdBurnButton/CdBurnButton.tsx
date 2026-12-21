import { useState } from "react";
import { CdBurnDialog } from "@/components/cd/CdBurnDialog/CdBurnDialog";
import { Button } from "@/components/common/Button/Button";
import {
  ButtonGroup,
  ButtonGroupSeparator,
} from "@/components/common/ButtonGroup/ButtonGroup";
import {
  ContextMenuCheckboxItem,
  ContextMenuHeading,
  ContextMenuOptionItem,
  ContextMenuSeparator,
} from "@/components/ContextMenu/ContextMenu";
import {
  IconChevronDown,
  IconDisc2,
  IconTestBurn,
  IconVerify,
} from "@/components/icons";
import { MenuButton } from "@/components/MenuButton/MenuButton";
import { burnSpeedLabel } from "@/lib/cd/cdBurnText";
import { t } from "@/lib/i18n/i18n";
import { isBurnActive, useCdBurnStore } from "@/store/useCdBurnStore";
import { useUpdaterStore } from "@/store/useUpdaterStore";
import type { CdBurnerCheck } from "@/types/cdBurn";

/**
 * Burn, with how to burn in a menu beside it. While this drive burns it is
 * Cancel (and Continue once the disc is wanted back); while another drive
 * burns it leads there. The toast tells how the burn is going.
 */
export function CdBurnButton({
  driveId,
  check,
  canBurn,
}: {
  driveId: string;
  /** What the drive can do; null until it has answered. */
  check: CdBurnerCheck | null;
  canBurn: boolean;
}) {
  const burn = useCdBurnStore((s) => (isBurnActive(s.burn) ? s.burn : null));
  const requestCancel = useCdBurnStore((s) => s.requestCancel);
  const continueWithDisc = useCdBurnStore((s) => s.continueWithDisc);
  const starting = useCdBurnStore((s) => s.starting);
  const options = useCdBurnStore((s) => s.options);
  const setOptions = useCdBurnStore((s) => s.setOptions);
  const start = useCdBurnStore((s) => s.start);
  // The restart at the end of an update would ruin the disc.
  const updating = useUpdaterStore((s) => s.status === "downloading");
  const show = useCdBurnStore((s) => s.show);
  const [dialogOpen, setDialogOpen] = useState(false);

  if (burn?.driveId === driveId) {
    return (
      <>
        {burn.status === "needsDisc" ? (
          <Button
            size="sm"
            title={t("library:cd.burn.screen.needsDiscBody")}
            onClick={() => void continueWithDisc()}
          >
            {t("library:cd.burn.screen.continue")}
          </Button>
        ) : null}
        <Button
          variant="secondary"
          size="sm"
          disabled={!burn.canCancel || burn.cancelling}
          onClick={requestCancel}
        >
          {burn.cancelling
            ? t("library:cd.burn.screen.cancelling")
            : t("library:cd.burn.screen.cancel")}
        </Button>
      </>
    );
  }

  if (burn) {
    return (
      <Button variant="secondary" size="sm" onClick={show}>
        <IconDisc2 />
        {t("library:cd.burn.burning")}
      </Button>
    );
  }

  const speeds = check?.writeSpeeds ?? [];
  const burnDisabled = !canBurn || !check || starting || updating;
  const chosenSpeed =
    options.speed != null && speeds.includes(options.speed)
      ? options.speed
      : null;
  return (
    <>
      <ButtonGroup>
        <Button
          variant="secondary"
          size="sm"
          disabled={burnDisabled}
          onClick={() => setDialogOpen(true)}
        >
          <IconDisc2 />
          {t("library:cd.burn.burn")}
        </Button>
        <ButtonGroupSeparator />
        <MenuButton
          ariaLabel={t("library:cd.burn.options.aria")}
          icon={<IconChevronDown />}
          triggerPlacement="below-start"
          disabled={!check || starting}
          layoutDeps={[speeds.length]}
        >
          {check?.canTestBurn ? (
            <ContextMenuCheckboxItem
              icon={<IconTestBurn />}
              label={t("library:cd.burn.options.testFirst")}
              checked={options.testFirst}
              onClick={() => setOptions({ testFirst: !options.testFirst })}
            />
          ) : null}
          <ContextMenuCheckboxItem
            icon={<IconVerify />}
            label={t("library:cd.burn.options.verifyAudio")}
            checked={options.verifyAudio}
            onClick={() => setOptions({ verifyAudio: !options.verifyAudio })}
          />
          {speeds.length > 0 ? (
            <>
              <ContextMenuSeparator />
              <ContextMenuHeading>
                {t("library:cd.burn.options.speed")}
              </ContextMenuHeading>
              <ContextMenuOptionItem
                label={t("library:cd.burn.options.maxSpeed")}
                selected={chosenSpeed == null}
                onClick={() => setOptions({ speed: null })}
              />
              {speeds.map((speed) => (
                <ContextMenuOptionItem
                  key={speed}
                  label={burnSpeedLabel(speed)}
                  selected={chosenSpeed === speed}
                  onClick={() => setOptions({ speed })}
                />
              ))}
            </>
          ) : null}
        </MenuButton>
      </ButtonGroup>
      <CdBurnDialog
        open={dialogOpen}
        onClose={() => setDialogOpen(false)}
        burnDisabled={burnDisabled}
        onBurn={() =>
          check && void start(driveId, { testBurn: check.canTestBurn, speeds })
        }
      />
    </>
  );
}
