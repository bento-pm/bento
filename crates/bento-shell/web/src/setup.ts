// The first terminal: installs the agent's tools, clones its repository, runs its command, then stays a shell.

/** Where a clone goes: by owner, since two may have the same name. Undefined: not an address of a repository. */
export function clonePath(repository: string): string | undefined {
  const names = repository.replace(/^[a-z+]+:\/\//i, "").replace(/\.git$/, "").split(/[/:]/).filter(Boolean).slice(1).slice(-2);
  return names.length && names.every((name) => /^[\w.-]*[\w-][\w.-]*$/.test(name)) ? `/data/work/${names.join("/")}` : undefined;
}

/** `bash -lc SETUP bento <repository> <its path> <branch> <command> <tool>…` */
export const SETUP = String.raw`
# Ctrl+C stops what runs, not what comes after.
trap : INT
say() { printf '\033[1m%s\033[0m\n' "$*"; }
repository=$1 path=$2 branch=$3 command=$4
shift 4
cd
for tool; do
  mise use -g -- "$tool" || say "$tool is not installed. To try again: mise use -g $tool"
done
if [ -n "$repository" ]; then
  if [ ! -d "$path/.git" ]; then
    sudo install -d -o user /data/work
    git clone -- "$repository" "$path" && sync ||
      say "Not cloned. If it asks who you are: gh auth login. Then: git clone $repository $path"
  fi
  cd "$path" 2>/dev/null
  if [ -n "$branch" ] && [ -d .git ]; then
    git fetch origin "$branch" && git switch "$branch" || say "This session goes on from the branch $branch, which is not checked out."
  fi
fi
eval "$command"
exec bash -l
`;
