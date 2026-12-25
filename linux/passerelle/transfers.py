"""File de transferts et modification d'un fichier distant. Sans interface : les travaux tournent dans un fil."""
import contextlib, filecmp, os, posixpath, shutil, threading, time, uuid

from .files import Cancelled, CommandError, Conflict, File, Job, current, join, local_size

BATCH, SMALL = 40, 4 << 20


def read_offset(pid, path):
    """Position de lecture d'un fichier par un autre processus : ni sftp ni curl ne donnent leur avancement hors d'un terminal."""
    try:
        want = os.stat(path)
        for fd in os.listdir(f"/proc/{pid}/fd"):
            with contextlib.suppress(OSError):
                s = os.stat(f"/proc/{pid}/fd/{fd}")
                if (s.st_ino, s.st_dev) == (want.st_ino, want.st_dev):
                    with open(f"/proc/{pid}/fdinfo/{fd}") as f:
                        return int(f.readline().split()[1])
    except (OSError, ValueError):
        pass
    return None


def version(path):
    s = os.stat(path)
    return f"{s.st_size} {s.st_mtime_ns}"


class Transfer:
    """Un fichier, ou un dossier avec tout son contenu. Pause = arrêter le programme, reprise = continuer à la taille arrivée."""

    def __init__(self, fs, source, destination, file=None):
        """`file` : téléchargement de cet élément distant ; sinon envoi de `source`."""
        self.fs, self.source, self.destination, self.file, self.upload = fs, source, destination, file, file is None
        self.name = posixpath.basename(source.rstrip("/"))
        self.state, self.error, self.note = "waiting", "", ""  # waiting, running, paused, done, cancelled, failed
        self.total, self.done, self.speed = None, 0, 0.0
        self.pieces, self.next, self.finished, self.partial, self.created = None, 0, 0, None, False
        self.job, self.wanted = None, "paused"

    @property
    def is_finished(self):
        return self.state in ("done", "cancelled")

    def pause(self):
        if self.state == "waiting":
            self.state = "paused"
        elif self.state == "running":
            self.wanted = "paused"
            self.job.cancel()

    def retry(self):
        if self.state in ("failed", "paused"):
            self.state = "waiting"

    def cancel(self):
        """Peut parler au serveur pour effacer le reste incomplet : à appeler hors du fil de l'interface."""
        if self.state == "running":
            self.wanted = "cancelled"
            self.job.cancel()
        elif not self.is_finished:
            self.state = "cancelled"
            self.clean()

    def abandon(self):
        """Version immédiate, quand l'onglet se ferme."""
        if self.state == "running":
            self.wanted = "cancelled"
            self.job.cancel()
        elif not self.is_finished:
            self.state = "cancelled"
        self.drop_parts()

    def run(self):
        if self.state != "waiting":
            return
        self.job, self.wanted, self.note = Job(), "paused", ""
        self.state = "running"
        current.job, stop = self.job, threading.Event()
        threading.Thread(target=self.measure, args=(stop,), daemon=True).start()
        try:
            self.work()
            self.done, state = self.total, "done"
        except Cancelled:
            state = self.wanted
        except (CommandError, OSError) as e:
            self.error, state = str(e), "failed"
        finally:
            stop.set()
            current.job = None
        self.speed = 0.0
        if state == "cancelled":
            self.clean()
        self.state = state

    # Travail

    def check(self):
        if self.job.cancelled:
            raise Cancelled()

    def work(self):
        if not self.fs.open:
            raise CommandError("La connexion est fermée. Reconnectez l'onglet puis reprenez.")
        if self.pieces is None:
            self.pieces = self.plan()
            self.total = sum(p[2] for p in self.pieces)
        while self.next < len(self.pieces):
            self.check()
            lot = []
            if self.partial != self.next:  # petits fichiers par lots : une commande chacun serait lent
                for p in self.pieces[self.next:self.next + BATCH]:
                    if p[2] >= SMALL:
                        break
                    lot.append(p)
            if len(lot) > 1:
                if self.upload:
                    self.fs.put_all([(p[0], p[1]) for p in lot])
                else:
                    self.fs.get_all([(p[0], self.part(p)) for p in lot])
                    for p in lot:
                        os.replace(self.part(p), p[1])
            else:
                lot = [self.pieces[self.next]]
                self.one(lot[0])
            self.finished += sum(p[2] for p in lot)
            self.next += len(lot)
            self.partial, self.done = None, self.finished

    @staticmethod
    def part(p):
        return p[1] + ".passerelle-part"

    def one(self, p):
        source, target, size, ver = p
        again = self.partial == self.next
        if self.upload:
            if version(source) != ver:  # reprise seulement si le fichier local est resté le même
                self.pieces[self.next] = (source, target, os.stat(source).st_size, version(source))
                self.partial, self.total = None, sum(q[2] for q in self.pieces)
                raise CommandError(f"« {os.path.basename(source)} » a changé pendant l'envoi. Reprenez pour envoyer la nouvelle version.")
            there = self.fs.stat(target)
            if not again:
                self.created = there is None
            can = again and self.fs.resume_put and there
            if not (can and size and there.size == size):
                self.partial = self.next
                (self.fs.resume_put if can and 0 < there.size < size else self.fs.put)(source, target)
            after = self.fs.stat(target)
            if after and after.size != size:
                raise CommandError(f"Transfert incomplet : {after.size} octets arrivés sur {size}. Reprenez pour continuer.")
            return
        part, have = self.part(p), local_size(self.part(p)) or 0
        resume = again and self.fs.resume_get and have > 0
        if resume:
            now = self.fs.stat(source)
            resume = not now or f"{now.size} {now.date}" == ver
        if resume and self.fs.overlap:  # après une coupure, sftp peut avoir écrit des blocs dans le désordre
            have = max(0, have - self.fs.overlap)
            os.truncate(part, have)
            resume = have > 0
        self.partial = self.next
        (self.fs.resume_get if resume else self.fs.get)(source, part)
        got = local_size(part)
        if got is None or (got < size and not self.file.is_link):  # un journal peut grossir pendant la lecture
            raise CommandError("Transfert incomplet. Reprenez pour continuer.")
        os.replace(part, target)

    def plan(self):
        out, target = [], join(self.destination, self.name)
        if self.upload:
            def walk(a, b, top):
                self.check()
                if not os.path.exists(a):
                    if top:
                        raise CommandError(f"Fichier introuvable : {a}")
                elif not os.path.isdir(a):
                    if os.path.isfile(a):  # ni tube ni périphérique
                        out.append((a, b, os.stat(a).st_size, version(a)))
                elif top or not os.path.islink(a):  # un lien vers un dossier peut boucler
                    with contextlib.suppress(CommandError):
                        self.fs.mkdir(b)  # existe peut-être déjà
                    for c in sorted(os.listdir(a)):
                        walk(os.path.join(a, c), join(b, c), False)
            walk(self.source, target, True)
        else:
            def walk(f, a, b):
                self.check()
                if not f.is_dir:
                    out.append((a, b, f.size, f"{f.size} {f.date}"))
                    return
                os.makedirs(b, exist_ok=True)
                for c in self.fs.list(a)[1]:
                    if not c.is_link:
                        walk(c, join(a, c.name), join(b, c.name))
            walk(self.file, self.source, target)
        return out

    def drop_parts(self):
        if not self.upload and self.pieces:
            for p in self.pieces[self.next:self.next + BATCH]:
                with contextlib.suppress(OSError):
                    os.unlink(self.part(p))

    def clean(self):
        self.drop_parts()
        if not self.upload or not self.pieces or self.next >= len(self.pieces) or self.partial != self.next:
            return
        target = self.pieces[self.next][1]
        if self.created:
            with contextlib.suppress(CommandError, OSError):
                self.fs.delete([File(posixpath.basename(target))], posixpath.dirname(target))
                return
        if self.fs.partial:
            self.note = f"Fichier incomplet sur le serveur : {target}"

    def measure(self, stop):
        last, since = self.done, time.monotonic()
        while not stop.wait(0.4):
            if not self.pieces or self.next >= len(self.pieces):
                continue
            p, process = self.pieces[self.next], self.job.process
            v = (read_offset(process.pid, p[0]) if process else None) if self.upload else local_size(self.part(p))
            if v is not None:
                self.done = self.finished + min(v, p[2])
            now = time.monotonic()
            v = max(0, self.done - last) / (now - since)
            self.speed = v if self.speed == 0 else self.speed * 0.7 + v * 0.3
            last, since = self.done, now


class Queue:
    """Un transfert à la fois, dans l'ordre. `finished` est appelé depuis le fil de travail."""
    # shortcut: un seul transfert à la fois par onglet, en lancer deux si les liaisons rapides restent sous-employées.

    def __init__(self, finished=lambda t: None):
        self.items, self.finished, self.thread, self.lock = [], finished, None, threading.Lock()

    @property
    def active(self):
        return [t for t in self.items if not t.is_finished]

    def add(self, items):
        self.items += items
        self.start()

    def start(self):
        with self.lock:
            if not self.thread:
                self.thread = threading.Thread(target=self.loop, daemon=True)
                self.thread.start()

    def loop(self):
        while True:
            with self.lock:
                t = next((t for t in self.items if t.state == "waiting"), None)
                if not t:
                    self.thread = None
                    return
            t.run()
            self.finished(t)

    def clear(self):
        self.items = self.active

    def resume(self):
        for t in self.active:
            t.retry()
        self.start()

    def reconnect(self, fs):
        for t in self.active:
            t.fs = fs

    def abandon(self):
        for t in self.active:
            t.abandon()


class RemoteEdit:
    """Un fichier distant ouvert dans un éditeur. La copie locale n'est effacée qu'une fois renvoyée."""
    LARGE = 20 << 20

    def __init__(self, fs, remote, parent):
        self.fs, self.remote, self.name = fs, remote, posixpath.basename(remote)
        self.folder = os.path.join(parent, uuid.uuid4().hex)
        self.local, self.original = os.path.join(self.folder, "copie", self.name), os.path.join(self.folder, "origine")
        self.sending, self.failure, self.failed = False, None, None
        os.makedirs(os.path.dirname(self.local), mode=0o700)
        try:
            fs.get(remote, self.local)
            os.chmod(self.local, 0o600)  # sftp recopie les droits : un fichier en lecture seule bloquerait l'éditeur
            shutil.copyfile(self.local, self.original)
        except BaseException:
            self.discard()
            raise
        self.sent = self.modified

    @property
    def modified(self):
        try:
            return os.stat(self.local).st_mtime_ns
        except OSError:
            return None

    @property
    def dirty(self):
        """L'éditeur a enregistré quelque chose que le serveur n'a pas."""
        return self.modified not in (None, self.sent)

    @property
    def waiting(self):
        """Un envoi automatique est à faire : pas après un échec, tant que rien de nouveau n'est enregistré."""
        return self.dirty and not self.sending and self.modified != self.failed

    def sync(self, force=False):
        """Rend vrai si le serveur a été mis à jour."""
        now = self.modified
        if now is None or self.sending or (now == self.sent and not force):
            return False
        if time.time_ns() - now < 300_000_000:  # l'éditeur écrit peut-être encore
            return False
        self.sending = True
        try:
            snapshot = os.path.join(self.folder, "envoi")
            shutil.copyfile(self.local, snapshot)
            if self.modified != now:
                return False
            changed = force or not filecmp.cmp(snapshot, self.original, shallow=False)
            if changed:
                self.fs.save(snapshot, self.remote, self.original, force)
                os.replace(snapshot, self.original)
            self.sent, self.failed, self.failure = now, None, None
            return changed
        except (CommandError, OSError) as e:
            self.failed, self.failure = now, e
            raise
        finally:
            self.sending = False

    @property
    def conflict(self):
        return isinstance(self.failure, Conflict)

    def discard(self):
        shutil.rmtree(self.folder, ignore_errors=True)
