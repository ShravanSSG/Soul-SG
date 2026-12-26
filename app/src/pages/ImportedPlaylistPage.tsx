import { useEffect, useMemo, useState } from 'react';
import { useNavigate, useParams } from 'react-router';
import { Trash2 } from 'lucide-react';
import { DetailHeader, detailButton } from '@/components/music/DetailHeader';
import { playList, shuffleList } from '@/components/music/play';
import { EmptyState } from '@/components/music/States';
import { TrackList } from '@/components/music/TrackList';
import { PageHeader } from '@/components/PageHeader';
import {
  ensureImportedPlaylistsLoaded,
  removeImportedPlaylist,
  toImportedHeaderInfo,
  toMusicTracks,
  useImportedPlaylists,
} from '@/data/music/importedPlaylists';
import { useArtworkColor } from '@/lib/artworkColor';
import { usePageTint } from '@/lib/usePageTint';
import { PlaylistSkeleton } from '@/skeletons/PageSkeletons';
import { toast } from '@/state/toast';
import { detailFooter } from './pageStyles';

/** A locally imported YouTube Music playlist snapshot, playable without Google sign-in. */
export default function ImportedPlaylistPage() {
  const id = decodeURIComponent(useParams().id ?? '');
  const navigate = useNavigate();
  const loaded = useImportedPlaylists((s) => s.loaded);
  const playlist = useImportedPlaylists((s) => s.playlists.find((p) => p.id === id) ?? null);
  const [removing, setRemoving] = useState(false);

  useEffect(() => {
    void ensureImportedPlaylistsLoaded();
  }, []);

  usePageTint(useArtworkColor(playlist?.thumbnail ?? null));

  const header = useMemo(() => (playlist ? toImportedHeaderInfo(playlist) : null), [playlist]);
  const tracks = useMemo(() => (playlist ? toMusicTracks(playlist.tracks) : []), [playlist]);

  if (!loaded) return <PlaylistSkeleton />;
  if (!playlist || !header) {
    return (
      <>
        <PageHeader title="Imported Playlist" />
        <EmptyState
          title="Playlist not found"
          detail="This imported playlist may have been removed from your local library."
        />
      </>
    );
  }

  const context = { source: { title: playlist.title, type: 'playlist' as const, id: playlist.id } };

  async function handleRemove() {
    if (removing || !playlist) return;
    setRemoving(true);
    try {
      await removeImportedPlaylist(playlist.id);
      toast(`Removed “${playlist.title}”`);
      navigate('/home', { replace: true });
    } catch {
      toast('Couldn’t remove this playlist');
    } finally {
      setRemoving(false);
    }
  }

  return (
    <>
      <DetailHeader
        info={header}
        source={context.source}
        canPlay={tracks.length > 0}
        onPlay={() => playList(tracks, 0, context)}
        onShuffle={() => shuffleList(tracks, context)}
        rightActions={
          <button
            type="button"
            className={detailButton.circle}
            aria-label="Remove imported playlist"
            title="Remove from local library"
            disabled={removing}
            onClick={() => void handleRemove()}
          >
            <Trash2 size={16} />
          </button>
        }
      />
      <TrackList tracks={tracks} variant="playlist" source={context.source} />
      <footer className={detailFooter}>
        <p>
          {header.meta}
          {playlist.truncated ? ' · Snapshot limit reached' : ''}
        </p>
      </footer>
    </>
  );
}
