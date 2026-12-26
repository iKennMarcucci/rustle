__rustle_nonce=${RUSTLE_NONCE-}
__rustle_aliases=${RUSTLE_ALIASES-}
__rustle_sync=${RUSTLE_HOST_SYNC-}
__rustle_run_file=${RUSTLE_RUN-}
unset RUSTLE_NONCE RUSTLE_ALIASES RUSTLE_HOST_SYNC RUSTLE_RUN

if [ -n "$__rustle_nonce" ]; then
  __rustle_running=
  __rustle_at_prompt=
  __rustle_fingerprint=
  __rustle_static=
  __rustle_user_debug=
  __rustle_user_exit=
  __rustle_captured=
  __rustle_history_line=
  __rustle_history_number=
  __rustle_history_known=
  __rustle_aliases_text=
  __rustle_aliases_names=
  __rustle_empty=
  __rustle_reset=
  __rustle_scratch=
  __rustle_version=$(( BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] ))
  __rustle_place=
  __rustle_folder=
  __rustle_hidden=
  __rustle_count=
  __rustle_taken=
  __rustle_traced=
  __rustle_typed=
  __rustle_hook='__rustle_debug_trap "$_"'
  __rustle_hex_limit=512
  __rustle_patience=5
  if [ "$__rustle_sync" = 1 ]; then
    __rustle_empty=$'\033[H\033[J\033[3J'
    __rustle_reset=$'\033[?1049l\033[?9l\033[?1000l\033[?1002l\033[?1003l\033[?1005l\033[?1006l\033[?1l\033[?66l\033[?25h\033[m\033[r'
    __rustle_hook="$__rustle_hook || ! :"
    __rustle_hex_limit=16384
    __rustle_patience=15
    if [ "$__rustle_version" -ge 404 ]; then
      __rustle_taken=$'\033]7777;'$__rustle_nonce$';A;\007'$__rustle_empty
    fi
    if [ -n "$__rustle_run_file" ] && { builtin : >| "$__rustle_run_file.out"; } 2>/dev/null; then
      __rustle_scratch=$__rustle_run_file.out
    fi
  fi

  __rustle_output() {
    if [ -z "$__rustle_scratch" ]; then
      REPLY=$("$@")
      return
    fi
    "$@" 2>/dev/null >| "$__rustle_scratch"
    REPLY=
    IFS= builtin read -r -d '' REPLY 2>/dev/null < "$__rustle_scratch"
    builtin : 2>/dev/null >| "$__rustle_scratch"
    REPLY=${REPLY%$'\n'}
  }

  __rustle_hex() {
    local LC_ALL=C
    local text=$1 piece part index code codes
    REPLY=
    if [ "${#text}" -gt "$__rustle_hex_limit" ]; then
      REPLY=$(builtin printf '%s' "$text" | /usr/bin/od -An -v -tx1 | /usr/bin/tr -d ' \n')
      return
    fi
    while [ -n "$text" ]; do
      piece=${text:0:256}
      text=${text:256}
      codes=()
      for (( index = 0; index < ${#piece}; index++ )); do
        builtin printf -v code '%d' "'${piece:index:1}"
        codes[index]=$(( code & 255 ))
      done
      builtin printf -v part '%02x' "${codes[@]}"
      REPLY=$REPLY$part
    done
  }

  __rustle_print() {
    builtin printf "$@" 2>/dev/null > /dev/tty
  }

  __rustle_mark() {
    local REPLY
    __rustle_hex "$2"
    __rustle_print '\033]7777;%s;%s;%s\007%s' "$__rustle_nonce" "$1" "$REPLY" "${3-}"
  }

  __rustle_metadata() {
    local us=$'\037' rs=$'\036' aliases functions options= fingerprint record name line value REPLY
    __rustle_output builtin alias -p
    aliases=$REPLY
    __rustle_output builtin compgen -A function
    functions=$REPLY
    builtin shopt -q autocd 2>/dev/null && options="o${us}autocd$rs"
    fingerprint="$aliases$us$functions$us$options$us$PATH$us${HISTFILE-}"
    [ "$fingerprint" = "$__rustle_fingerprint" ] && return
    __rustle_fingerprint=$fingerprint
    record=
    while IFS= read -r line; do
      case $line in
        alias\ *=*) ;;
        *) continue ;;
      esac
      line=${line#alias }
      name=${line%%=*}
      eval "value=${line#*=}"
      record="${record}a$us$name$us$value$rs"
    done <<< "$aliases"
    while IFS= read -r name; do
      case $name in
        __rustle_*|'') ;;
        *) record="${record}f$us$name$rs" ;;
      esac
    done <<< "$functions"
    record="$record${__rustle_static}${options}p$us$PATH$rs"
    [ -n "${HISTFILE-}" ] && record="${record}h$us$HISTFILE$rs"
    __rustle_mark M "$record"
  }

  __rustle_aliases_sync() {
    local code=$? text= line name IFS=$' \t\n'
    [ -n "$__rustle_aliases" ] || return $code
    if [ -f "$__rustle_aliases" ] && [ -r "$__rustle_aliases" ]; then
      IFS= builtin read -r -d '' text < "$__rustle_aliases"
    fi
    [ "$text" = "$__rustle_aliases_text" ] && return $code
    if [ "$1" = submit ] && [ -n "$text" ] && ! BASH_ENV= "$BASH" -n "$__rustle_aliases" 2>/dev/null; then
      return $code
    fi
    __rustle_aliases_text=$text
    for name in $__rustle_aliases_names; do
      builtin unalias -- "$name" 2>/dev/null
    done
    __rustle_aliases_names=
    while IFS= builtin read -r line; do
      case $line in
        alias\ *=*) ;;
        *) continue ;;
      esac
      name=${line#alias }
      name=${name%%=*}
      case $name in
        ''|[-+]*|*[!A-Za-z0-9_.+:@,%-]*) ;;
        *) __rustle_aliases_names="$__rustle_aliases_names $name" ;;
      esac
    done <<< "$text"
    [ -n "$text" ] && builtin . "$__rustle_aliases"
    return $code
  }

  __rustle_capture() {
    __rustle_captured=$2
  }

  __rustle_trap_body() {
    __rustle_captured=
    if [ -n "$1" ]; then
      eval "__rustle_capture ${1#trap }"
    fi
    REPLY=$__rustle_captured
  }

  __rustle_last_entry() {
    HISTTIMEFORMAT= builtin history 1
  }

  __rustle_latest_history() {
    local line
    __rustle_output __rustle_last_entry
    line=$REPLY
    line=${line#"${line%%[! ]*}"}
    __rustle_history_line=$line
    REPLY=${line%%[!0-9]*}
  }

  __rustle_new_history() {
    local line number
    __rustle_latest_history
    number=$REPLY
    REPLY=
    if [ -n "$number" ] && [ "$number" != "$__rustle_history_number" ]; then
      __rustle_history_number=$number
      line=${__rustle_history_line#"$number"}
      line=${line#?}
      REPLY=${line# }
    fi
  }

  __rustle_command_text() {
    __rustle_new_history
    [ -n "$REPLY" ] || REPLY=$BASH_COMMAND
  }

  __rustle_ran() {
    local count='\#'
    [ "$__rustle_sync" = 1 ] && [ "$__rustle_version" -ge 404 ] || return
    count=${count@P}
    [ "$count" != "$__rustle_count" ] || return
    __rustle_count=$count
  }

  __rustle_debug() {
    [ "$__rustle_sync" = 1 ] || [ -z "$COMP_LINE" ] || return
    [ -n "$__rustle_at_prompt" ] || return
    __rustle_at_prompt=
    case $BASH_COMMAND in
      __rustle_precmd*) return ;;
    esac
    __rustle_running=1
    local REPLY
    __rustle_command_text
    __rustle_mark C "$REPLY" "$__rustle_empty"
  }

  __rustle_forget_secret() {
    local rest terminal
    if [ -n "$__rustle_hidden" ] && [ "$1" != 0 ]; then
      terminal=$(command stty -g 2>/dev/null < /dev/tty)
      command stty -echo 2>/dev/null < /dev/tty
      __rustle_print '\033[5n'
      while IFS= builtin read -r -s -d n -t 1 rest; do
        case $rest in
          *$'\033[0') break ;;
        esac
      done 2>/dev/null < /dev/tty
      command stty "$terminal" 2>/dev/null < /dev/tty
    fi
    __rustle_hidden=
    case " $2" in
      *\ read\ *) rest=" ${2#*read }" ;;
      *) return 0 ;;
    esac
    while [ "$rest" != "${rest#* -}" ]; do
      rest=${rest#* -}
      case ${rest%%[!a-zA-Z]*} in
        *[nN]*)
          __rustle_hidden=
          return 0
          ;;
        *s*) __rustle_hidden=1 ;;
      esac
    done
  }

  __rustle_debug_trap() {
    __rustle_code=${PIPESTATUS[0]}
    if [ "$__rustle_sync" = 1 ]; then
      case $BASH_SUBSHELL${FUNCNAME[1]-}/$BASH_COMMAND in
        0__rustle_run/__rustle_give*|0__rustle_run/'builtin eval "$__rustle_text"') return ;;
        0__rustle_run/*) [ -n "${__rustle_inside-}" ] || return 0 ;;
        0/__rustle_run*) __rustle_traced=1 ;;
        [!0]*|0__rustle_*) return ;;
      esac
      __rustle_forget_secret "$__rustle_code" "$BASH_COMMAND"
      case ${PROMPT_COMMAND-} in
        __rustle_precmd*) ;;
        *) __rustle_wrap_prompt_command ;;
      esac
    fi
    case $BASH_COMMAND in
      __rustle_aliases_sync*) return ;;
    esac
    __rustle_debug
    if [ -n "$__rustle_user_debug" ]; then
      eval "$__rustle_user_debug"
    fi
  }

  __rustle_wrap_prompt_list() {
    local places place text first last
    places=("${!PROMPT_COMMAND[@]}")
    first=${places[0]}
    last=${places[${#places[@]} - 1]}
    for place in "${places[@]}"; do
      text=${PROMPT_COMMAND[place]}
      if [ "$place" != "$last" ]; then
        text=${text%$'\n__rustle_ready'}
      fi
      if [ "$place" = "$first" ]; then
        text=$'__rustle_precmd\n'${text#$'__rustle_precmd\n'}
      fi
      if [ "$place" = "$last" ]; then
        text=${text%$'\n__rustle_ready'}$'\n__rustle_ready'
      fi
      [ "$text" = "${PROMPT_COMMAND[place]}" ] || PROMPT_COMMAND[place]=$text
    done
  }

  __rustle_wrap_prompt_command() {
    if [ "$__rustle_sync" = 1 ] && [ "$__rustle_version" -ge 501 ] && [ -n "${PROMPT_COMMAND[*]-}" ]; then
      __rustle_wrap_prompt_list
      return
    fi
    if [ "$__rustle_sync" = 1 ]; then
      PROMPT_COMMAND=${PROMPT_COMMAND-}
    fi
    case $PROMPT_COMMAND in
      __rustle_precmd*) ;;
      *) PROMPT_COMMAND="__rustle_precmd${PROMPT_COMMAND:+
$PROMPT_COMMAND}" ;;
    esac
    case $PROMPT_COMMAND in
      *__rustle_ready) ;;
      *) PROMPT_COMMAND="$PROMPT_COMMAND
__rustle_ready" ;;
    esac
  }

  __rustle_locate() {
    REPLY=$PWD
    [ "$__rustle_sync" = 1 ] || return
    if [ "$PWD" != "$__rustle_place" ]; then
      __rustle_place=$PWD
      __rustle_output builtin pwd -W 2>/dev/null
      __rustle_folder=${REPLY//\//\\}
    fi
    REPLY=${__rustle_folder:-$PWD}
  }

  __rustle_precmd() {
    local code=$? REPLY
    if [ "$__rustle_sync" = 1 ]; then
      builtin set +e
    fi
    if [ -n "$__rustle_running" ]; then
      __rustle_running=
      __rustle_mark D "$code" "$__rustle_reset$__rustle_empty"
    elif [ -n "$__rustle_history_known" ]; then
      __rustle_new_history
      if __rustle_ran || [ -n "$REPLY" ]; then
        __rustle_mark E "${__rustle_typed:-$REPLY}" "$__rustle_empty"
        __rustle_mark D "$code" "$__rustle_reset$__rustle_empty"
      fi
    fi
    __rustle_locate
    __rustle_mark P "$REPLY"
    __rustle_aliases_sync ${__rustle_sync:+submit}
    __rustle_metadata
    __rustle_wrap_prompt_command
    return $code
  }

  __rustle_unread() {
    local part end=$'\033[23;8'
    REPLY=
    __rustle_print '\0337'
    __rustle_mark U line
    while IFS= builtin read -r -s -d '~' -t "$__rustle_patience" part; do
      case $part in
        *"$end")
          REPLY=$REPLY${part%"$end"}
          builtin read -r -s -n 1 -t 1 part
          break
          ;;
      esac
      REPLY=$REPLY$part~
    done
    __rustle_print '\0338\033[J'
  }

  __rustle_tell_taken() {
    [ -n "$__rustle_taken" ] || return 0
    PS0=${PS0-}
    PS0=${PS0#"$__rustle_taken"}
    if [ -t 2 ]; then
      PS0=$__rustle_taken$PS0
    fi
  }

  __rustle_ready() {
    local code=$? REPLY
    PS1=
    PS2=
    __rustle_typed=
    __rustle_tell_taken
    if [ -z "$__rustle_history_known" ]; then
      __rustle_history_known=1
      __rustle_latest_history
      __rustle_history_number=$REPLY
    fi
    __rustle_unread
    __rustle_ran
    __rustle_at_prompt=1
    __rustle_mark B "$REPLY" "$__rustle_empty"
    return $code
  }

  __rustle_exit() {
    if [ -n "$__rustle_user_exit" ]; then
      eval "$__rustle_user_exit"
    fi
    if [ -r "$HOME/.bash_logout" ]; then
      . "$HOME/.bash_logout"
    fi
  }

  __rustle_clear() {
    __rustle_mark L ''
    command clear "$@"
  }

  __rustle_keys() {
    local map
    for map in emacs vi-insert; do
      builtin bind -m "$map" '"\e[5998~": kill-whole-line'
      builtin bind -m "$map" '"\e[5997~": quoted-insert'
    done
    builtin bind -m vi-command '"\e[5998~": "i\e[5998~"'
    for map in emacs vi-insert vi-command; do
      if [ "$__rustle_sync" != 1 ]; then
        builtin bind -m "$map" -x '"\C-x\C-]": __rustle_aliases_sync submit "$_"'
      elif [ "$__rustle_version" -ge 403 ]; then
        builtin bind -m "$map" -x '"\e[5996~": __rustle_aliases_sync submit "$_"'
      fi
    done
  }

  __rustle_give() {
    return "$1"
  }

  __rustle_run() {
    local __rustle_last=$? __rustle_inside= __rustle_text=
    if [ -n "$__rustle_run_file" ]; then
      IFS= builtin read -r -d '' __rustle_text < "$__rustle_run_file"
      builtin : >| "$__rustle_run_file"
    else
      IFS= builtin read -r -d '' __rustle_text < "$1"
      command rm -f -- "$1"
    fi
    builtin history -s -- "$__rustle_text"
    builtin set --
    if [ "$__rustle_sync" = 1 ]; then
      __rustle_typed=__rustle_run
      if [ -n "$__rustle_traced" ]; then
        __rustle_traced=
        builtin trap "$__rustle_hook" DEBUG
      fi
      __rustle_inside=1
      __rustle_give "$__rustle_last"
    fi
    builtin eval "$__rustle_text"
  }

  __rustle_install() {
    local us=$'\037' rs=$'\036' name REPLY
    __rustle_output builtin compgen -b
    while IFS= read -r name; do
      __rustle_static="${__rustle_static}b$us$name$rs"
    done <<< "$REPLY"
    __rustle_output builtin compgen -k
    while IFS= read -r name; do
      __rustle_static="${__rustle_static}r$us$name$rs"
    done <<< "$REPLY"
    __rustle_output builtin type -t clear
    case $REPLY in
      alias|function) ;;
      *) eval 'clear() { __rustle_clear "$@"; }' ;;
    esac
    __rustle_trap_body "$__rustle_user_debug"
    __rustle_user_debug=$REPLY
    __rustle_trap_body "$__rustle_user_exit"
    __rustle_user_exit=$REPLY
    __rustle_wrap_prompt_command
    if [ "$__rustle_sync" = 1 ] && [ -z "$1" ]; then
      builtin trap '__rustle_wrap_prompt_command' RETURN
    fi
    __rustle_keys
    __rustle_aliases_sync ${__rustle_sync:+prompt}
    __rustle_mark R "bash $BASH_VERSION" "$__rustle_empty"
  }
fi

if [ -r /etc/profile ]; then
  . /etc/profile
fi
if [ -r "$HOME/.bash_profile" ]; then
  . "$HOME/.bash_profile"
elif [ -r "$HOME/.bash_login" ]; then
  . "$HOME/.bash_login"
elif [ -r "$HOME/.profile" ]; then
  . "$HOME/.profile"
fi

if [ -n "$__rustle_nonce" ]; then
  if [ "$__rustle_sync" = 1 ]; then
    builtin set +e
  fi
  __rustle_user_debug=$(builtin trap -p DEBUG)
  __rustle_user_exit=$(builtin trap -p EXIT)
  __rustle_install "${__rustle_sync:+$(builtin trap -p RETURN)}"
  builtin trap "$__rustle_hook" DEBUG
  builtin trap '__rustle_exit' EXIT
fi
