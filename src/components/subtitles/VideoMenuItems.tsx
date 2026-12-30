import { DropdownMenuItem } from "@/components/ui/dropdown-menu";
import type { SubtitleVideo } from "@/features/speech/subtitlesWindow";
import { nameParts } from "./subtitlesBarModel";

/** The name of a video. The line does not wrap: a long name shortens before its end (`nameParts`). */
export function VideoName({ name }: { name: string }) {
  const [start, end] = nameParts(name);
  return (
    <span className="flex min-w-0 whitespace-pre">
      {/* The class `truncate` would show two spaces as one. */}
      <span className="overflow-hidden text-ellipsis">{start}</span>
      {end === "" ? null : <span className="shrink-0">{end}</span>}
    </span>
  );
}

/** The items of a menu that selects a video, one for each video of the timeline. */
export function VideoMenuItems({
  videos,
  isDisabled,
  onChoose,
}: {
  videos: readonly SubtitleVideo[];
  isDisabled?: (video: SubtitleVideo) => boolean;
  onChoose: (video: SubtitleVideo) => void;
}) {
  return videos.map((video) => (
    <DropdownMenuItem
      key={video.sourceId}
      aria-label={video.name}
      title={video.name}
      disabled={isDisabled?.(video)}
      onSelect={() => {
        onChoose(video);
      }}
    >
      <VideoName name={video.name} />
    </DropdownMenuItem>
  ));
}
