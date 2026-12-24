import {
  ArrowLeft,
  ArrowLeftRight,
  ArrowUpDown,
  AudioWaveform,
  BoomBox,
  Braces,
  CalendarPlus,
  CassetteTape,
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  ChevronsLeftRightEllipsis,
  CircleQuestionMark,
  Clock,
  Columns3,
  Compass,
  Copy,
  Crop,
  Disc,
  Disc3,
  DiscAlbum,
  Download,
  Eject,
  Ellipsis,
  ExternalLink,
  EyeOff,
  FileMusic,
  FileQuestionMark,
  FlaskConical,
  FolderCog,
  FolderOpen,
  FolderPen,
  FolderSymlink,
  Glasses,
  GlobeX,
  GripVertical,
  HardDrive,
  IdCard,
  Image,
  Import,
  Info,
  Link,
  List,
  ListEnd,
  ListFilter,
  ListIndentDecrease,
  ListMusic,
  ListPlus,
  ListX,
  Maximize,
  MessagesSquare,
  MicVocal,
  Minimize,
  Music,
  OctagonAlert,
  OctagonX,
  Package,
  PackagePlus,
  Palette,
  Pencil,
  Pin,
  Plus,
  RefreshCw,
  Repeat,
  Repeat1,
  Replace,
  RotateCcw,
  RotateCcwClock,
  Search,
  Settings,
  ShieldCheck,
  Smartphone,
  Shuffle,
  SquareArrowOutUpRight,
  Star,
  Trash2,
  TriangleAlert,
  Unlink,
  Upload,
  UserRound,
  Volume2,
  VolumeX,
  X,
  Tags,
} from "lucide-react";
import type { LucideProps } from "lucide-react";
import { useId, type ComponentType, type SVGProps } from "react";

/**
 * Spiral's icon set. Almost everything is a thin alias over a
 * [Lucide](https://lucide.dev) icon (ISC; credited in About -> Licenses via the
 * generated NOTICE). Import by the `Icon*` name here so swapping the glyph
 * behind a name is a one-line change. The brandmark and the window-caption
 * glyphs are custom and live at the bottom.
 */
type IconProps = SVGProps<SVGSVGElement>;

type LucideIcon = ComponentType<LucideProps>;

/** A Lucide icon drawn solid, for transport controls and the filled star. */
function solid(Icon: LucideIcon): LucideIcon {
  function Solid(props: LucideProps) {
    return <Icon fill="currentColor" {...props} />;
  }
  return Solid;
}

export const IconShuffle = Shuffle;
export const IconSetList = List;
export const IconColumns = Columns3;
export const IconHide = EyeOff;
export const IconRepeat = Repeat;
export const IconRepeatOne = Repeat1;
export const IconVolume = Volume2;
export const IconVolumeMute = VolumeX;
export const IconDisc2 = Disc3;
export const IconTestBurn = FlaskConical;
export const IconVerify = ShieldCheck;
export const IconCassette = CassetteTape;
export const IconBack = ArrowLeft;
export const IconSearch = Search;
export const IconTracks = Music;
export const IconImage = Image;
export const IconAlbums = DiscAlbum;
export const IconArtists = UserRound;
export const IconGenres = Tags;
export const IconDisc = Disc;
export const IconEject = Eject;
export const IconPlaylists = ListMusic;
export const IconPlaylistAdd = ListPlus;
export const IconRemoveFromPlaylist = ListX;
export const IconPencil = Pencil;
export const IconBraces = Braces;
export const IconInfo = Info;
export const IconStar = solid(Star);
export const IconReplace = Replace;
export const IconImport = Import;
export const IconExport = Upload;
export const IconFolderCog = FolderCog;
export const IconFolderPen = FolderPen;
export const IconOpenFolder = FolderOpen;
export const IconFolderLink = FolderSymlink;
export const IconUnlink = Unlink;
export const IconRefresh = RefreshCw;
export const IconPackage = Package;
export const IconPackagePlus = PackagePlus;
export const IconPalette = Palette;
export const IconIdCard = IdCard;
export const IconChevronLeft = ChevronLeft;
export const IconChevronRight = ChevronRight;
export const IconChevronDown = ChevronDown;
export const IconCheck = Check;
export const IconCopy = Copy;
export const IconConvert = ArrowLeftRight;
export const IconReset = RotateCcw;
export const IconClose = X;
export const IconMore = Ellipsis;
export const IconHelp = CircleQuestionMark;
export const IconWarning = TriangleAlert;
export const IconMissingFile = FileQuestionMark;
export const IconAddToQueue = ListEnd;
export const IconRemoveFromQueue = ListIndentDecrease;
export const IconDelete = Trash2;
export const IconGrip = GripVertical;
export const IconPopOut = SquareArrowOutUpRight;
export const IconBoombox = BoomBox;
export const IconMaximize = Maximize;
export const IconMinimize = Minimize;
export const IconAlwaysOnTop = Pin;
export const IconClock = Clock;
export const IconMicrophone = MicVocal;
export const IconCancel = OctagonX;
export const IconFileMusic = FileMusic;
export const IconBitrate = ChevronsLeftRightEllipsis;
export const IconAudioWaveform = AudioWaveform;
export const IconVisualizer = IconAudioWaveform;
export const IconHardDrive = HardDrive;
export const IconCalendarPlus = CalendarPlus;
export const IconGlasses = Glasses;
export const IconLink = Link;
export const IconExternalLink = ExternalLink;
export const IconDownload = Download;
export const IconCrop = Crop;
export const IconArrowUpDown = ArrowUpDown;
export const IconListFilter = ListFilter;
export const IconListX = ListX;
export const IconErrorAlert = OctagonAlert;
export const IconUndoClock = RotateCcwClock;
export const IconDisconnected = GlobeX;
export const IconPlus = Plus;
export const IconSettings = Settings;
export const IconSmartphone = Smartphone;
export const IconMessagesSquare = MessagesSquare;
export const IconStarOutline = Star;
export const IconCompass = Compass;

// Custom glyphs (no Lucide equivalent).

/** The brandmark's two notes, in glyph space (centred on 510, 501.75). */
export const BRANDMARK_NOTES =
  "M353.53 433.66C349.59 435.56 347.03 439.54 343.82 442.46C327.74 457.1 319.55 474.83 322.92 496.98C323.61 501.51 325.65 505.87 327.09 510.19C336.24 537.74 364.43 563.34 388.74 577.75C397.3 582.82 406.86 587.76 416.66 589.97C435.13 594.13 452.74 594.31 470.31 586.74C472.71 585.7 475.03 584.89 477.18 583.32C495.49 569.94 503.88 550.69 501.02 527.94C499.96 519.56 496.21 512.14 492.67 504.64C489.83 498.64 486.85 490.3 481.79 485.99C479.31 482.03 476.83 478.07 474.35 474.11C471.38 469.13 468.4 464.15 465.42 459.16C464.29 457.31 463.15 455.45 462.02 453.59C459.02 444.61 454.86 436.72 454.79 426.9C454.6 401.11 478.72 379.14 496.66 363.39C499.14 361.21 502 359.37 504.38 357.09C525.4 337.01 548 318.36 569.98 299.25C589.76 282.05 608.96 263.89 629.02 246.99C643.7 234.62 657.74 221.38 671.91 208.54C676.9 204.02 685.9 198.71 687.97 191.98C691.11 181.8 684.04 174.99 676.96 168.86C663.71 157.39 655.89 165.21 645.29 174.44C634.26 184.05 623.35 193.67 612.45 203.33C606.03 209.01 599.92 215.25 593.21 220.58C577.91 232.75 563.86 246.75 549.14 259.69C517.49 287.51 486.41 316.16 454.62 343.77C430.91 364.36 407.72 385.43 384.19 406.17C374.71 414.53 361.59 424.22 353.53 433.66Z M666.47 569.84C670.41 567.94 672.97 563.96 676.18 561.04C692.26 546.4 700.45 528.67 697.08 506.52C696.39 501.99 694.35 497.63 692.91 493.31C683.76 465.76 655.57 440.16 631.26 425.75C622.7 420.68 613.14 415.74 603.34 413.53C584.87 409.37 567.26 409.19 549.69 416.76C547.29 417.8 544.97 418.61 542.82 420.18C524.51 433.56 516.12 452.81 518.98 475.56C520.04 483.94 523.79 491.36 527.33 498.86C530.17 504.86 533.15 513.2 538.21 517.51C540.69 521.47 543.17 525.43 545.65 529.39C548.62 534.37 551.6 539.35 554.58 544.34C555.71 546.19 556.85 548.05 557.98 549.91C560.98 558.89 565.14 566.78 565.21 576.6C565.4 602.39 541.28 624.36 523.34 640.11C520.86 642.29 518 644.13 515.62 646.41C494.6 666.49 472 685.14 450.02 704.25C430.24 721.45 411.04 739.61 390.98 756.51C376.3 768.88 362.26 782.12 348.09 794.96C343.1 799.48 334.1 804.79 332.03 811.52C328.89 821.7 335.96 828.51 343.04 834.64C356.29 846.11 364.11 838.29 374.71 829.06C385.74 819.45 396.65 809.83 407.55 800.17C413.97 794.49 420.08 788.25 426.79 782.92C442.09 770.75 456.14 756.75 470.86 743.81C502.51 715.99 533.59 687.34 565.38 659.73C589.09 639.14 612.28 618.07 635.81 597.33C645.29 588.97 658.41 579.28 666.47 569.84Z";
/** The middle of {@link BRANDMARK_NOTES}. */
export const BRANDMARK_CENTER = { x: 510, y: 501.75 };
/** The notes' heads, the brand's leaf colour in the two-tone mark. */
const BRANDMARK_HEADS =
  "M472.25 476.98C475.17 480.24 478.1 483.49 481.02 486.75C481.28 486.5 481.53 486.24 481.79 485.99C486.85 490.3 489.83 498.64 492.67 504.64C496.21 512.14 499.96 519.56 501.02 527.94C503.88 550.69 495.49 569.94 477.18 583.32C475.03 584.89 472.71 585.7 470.31 586.74C452.74 594.31 435.13 594.13 416.66 589.97C406.86 587.76 397.3 582.82 388.74 577.75C364.43 563.34 336.24 537.74 327.09 510.19C325.65 505.87 323.61 501.51 322.92 496.98C319.55 474.83 327.74 457.1 343.82 442.46C347.03 439.54 349.59 435.56 353.53 433.66C357.2 433.4 360.53 431 364.24 430.22C370.05 429.01 376.1 428.73 382.01 429.14C406.99 430.86 431.49 443.22 450.93 458.53C455.61 462.22 460.24 466.04 464.7 469.98C467.27 472.23 469.47 475.11 472.25 476.98Z M547.75 526.52C544.83 523.26 541.9 520.01 538.98 516.75C538.72 517 538.47 517.26 538.21 517.51C533.15 513.2 530.17 504.86 527.33 498.86C523.79 491.36 520.04 483.94 518.98 475.56C516.12 452.81 524.51 433.56 542.82 420.18C544.97 418.61 547.29 417.8 549.69 416.76C567.26 409.19 584.87 409.37 603.34 413.53C613.14 415.74 622.7 420.68 631.26 425.75C655.57 440.16 683.76 465.76 692.91 493.31C694.35 497.63 696.39 501.99 697.08 506.52C700.45 528.67 692.26 546.4 676.18 561.04C672.97 563.96 670.41 567.94 666.47 569.84C662.8 570.1 659.47 572.5 655.76 573.28C649.95 574.49 643.9 574.77 637.99 574.36C613.01 572.64 588.51 560.28 569.07 544.97C564.39 541.28 559.76 537.46 555.3 533.52C552.73 531.27 550.53 528.39 547.75 526.52Z";
/** Centres the glyph in the brandmark's viewBox. */
const BRANDMARK_PLACE = `translate(188 338.75) translate(${-BRANDMARK_CENTER.x} ${-BRANDMARK_CENTER.y})`;

/** The Spiral brandmark glyph (brand kit `glyph-currentcolor`), filled with the text colour. */
export function IconBrandmark(props: IconProps) {
  return (
    <svg viewBox="-2 -2 380 681.5" fill="currentColor" {...props}>
      <g transform={BRANDMARK_PLACE}>
        <path fillRule="evenodd" d={BRANDMARK_NOTES} />
      </g>
    </svg>
  );
}

/**
 * The brandmark in the brand's two colours: the notes in `--brandmark-ink`
 * and their heads in `--brandmark-leaf`, each the text colour when unset.
 */
export function IconBrandmarkTwoTone(props: IconProps) {
  const clip = `${useId().replace(/:/g, "")}-notes`;
  return (
    <svg viewBox="-2 -2 380 681.5" {...props}>
      <defs>
        <clipPath id={clip}>
          <path clipRule="evenodd" d={BRANDMARK_NOTES} />
        </clipPath>
      </defs>
      <g transform={BRANDMARK_PLACE}>
        <path
          fillRule="evenodd"
          d={BRANDMARK_NOTES}
          style={{ fill: "var(--brandmark-ink, currentColor)" }}
        />
        <path
          fillRule="evenodd"
          d={BRANDMARK_HEADS}
          clipPath={`url(#${clip})`}
          style={{ fill: "var(--brandmark-leaf, currentColor)" }}
        />
      </g>
    </svg>
  );
}

/** Caption-bar minimize (horizontal rule). */
export function IconWindowMinimize(props: IconProps) {
  return (
    <svg viewBox="0 0 12 12" fill="currentColor" aria-hidden {...props}>
      <rect x="2" y="5.25" width="8" height="1.5" rx="0.5" />
    </svg>
  );
}

/** Caption-bar maximize (single square). */
export function IconWindowMaximize(props: IconProps) {
  return (
    <svg
      viewBox="0 0 12 12"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.25"
      aria-hidden
      {...props}
    >
      <rect x="2.25" y="2.25" width="7.5" height="7.5" rx="0.5" />
    </svg>
  );
}

/** Caption-bar restore (overlapping squares). */
export function IconWindowRestore(props: IconProps) {
  return (
    <svg
      viewBox="0 0 12 12"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.25"
      aria-hidden
      {...props}
    >
      <path d="M3.5 4.25h4.25V8.5H3.5z" />
      <path d="M4.75 3.5h4.25v4.25" />
    </svg>
  );
}

/** Solid transport glyphs, kept from the original set (Lucide's outlines read too light on the transport buttons). */
export function IconPlay(props: IconProps) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="currentColor"
      stroke="currentColor"
      strokeWidth="1.5"
      strokeLinejoin="round"
      aria-hidden
      {...props}
    >
      <path d="M8 5v14l11-7L8 5z" />
    </svg>
  );
}

export function IconPause(props: IconProps) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="currentColor"
      stroke="currentColor"
      strokeWidth="1.5"
      strokeLinejoin="round"
      aria-hidden
      {...props}
    >
      <rect x="6.75" y="6" width="2.5" height="12" />
      <rect x="14.75" y="6" width="2.5" height="12" />
    </svg>
  );
}

export function IconPrevious(props: IconProps) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="currentColor"
      stroke="currentColor"
      strokeWidth="1.5"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden
      {...props}
    >
      <path d="M6 6v12" />
      <path d="M10.5 12 18 18V6z" />
    </svg>
  );
}

export function IconNext(props: IconProps) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="currentColor"
      stroke="currentColor"
      strokeWidth="1.5"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden
      {...props}
    >
      <path d="M18 6v12" />
      <path d="M13.5 12 6 18V6z" />
    </svg>
  );
}
