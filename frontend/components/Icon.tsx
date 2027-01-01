const paths = {
  file: "M5 3H14L19 8V21H5ZM14 3V8H19M9 12H15M9 16H14",
  sun: "M17 12A5 5 0 1 1 7 12A5 5 0 1 1 17 12M12 2V4M12 20V22M2 12H4M20 12H22M5 5L6.5 6.5M19 19L17.5 17.5M5 19L6.5 17.5M19 5L17.5 6.5",
  link: "M10 14L14 10M9 8L12 5A5 5 0 0 1 19 12L16 15M15 16L12 19A5 5 0 0 1 5 12L8 9",
  download: "M12 3V15M7 10L12 15L17 10M4 15V20H20V15",
  code: "M7 7L2 12L7 17M17 7L22 12L17 17M14 4L10 20",
  left: "M3 4H21V20H3ZM10 4V20",
  right: "M3 4H21V20H3ZM14 4V20",
  sliders: "M3 7H8M12 7H21M3 17H14M18 17H21M8 4V10H12V4ZM14 14V20H18V14Z",
  pointer: "M4 3L20 12L13 14L10 21Z",
  hand: "M7 12V6Q9 3 11 6V12V4Q13 1 15 4V12V6Q17 3 19 6V12V9Q22 7 22 10V15Q21 22 14 22Q9 22 7 19L2 12Q2 9 5 10L7 13Z",
  minus: "M5 12H19",
  plus: "M5 12H19M12 5V19",
  fit: "M3 9V3H9M15 3H21V9M21 15V21H15M9 21H3V15",
  moon: "M21 13A9 9 0 0 1 11 3A9 9 0 1 0 21 13Z",
};
export default function Icon({ name }: { name: keyof typeof paths }) {
  return (
    <svg
      aria-hidden="true"
      width="17"
      height="17"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d={paths[name]} />
    </svg>
  );
}
