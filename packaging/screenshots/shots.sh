#!/bin/zsh
# shots.sh OUT : every picture, both languages and themes, as the app draws it (2280x1560) in OUT/{en,zh}.
set -e
here=${0:A:h}; out=${1:A}
# Off every control, so nothing shows as hovered.
away="input:move~620~28"
for lang in en zh; do
  mkdir -p $out/$lang
  if [[ $lang = en ]]; then note="Eigenvalues"; else note="特征值"; fi
  for theme in light:paper dark:ink; do
    name=${theme%%:*}; palette=${theme##*:}
    raw=$out/.raw-$lang-$name; mkdir -p $raw
    shot() { print -n "$1=$raw/first.png;$away=$out/$lang/$2-$name.png;" }
    # Each run gets a new profile: the app keeps what it did in the last one.
    # `before`: the sample lecture is previewed on Home, and not a note yet.
    for phase in both speech before narrow narrow-before; do
      profile=$out/.profile-$lang-$name-$phase
      [[ -e $profile ]] && trash $profile
      python3 $here/seed.py $lang $profile ${phase#narrow-}
      export DEMO_PHASE=speech; [[ $phase = both ]] && DEMO_PHASE=both
      if [[ $phase = both ]]; then
        # Opens the finished tasks, as a person would.
        $here/capture.sh $profile $lang $palette "tasks=$raw/first.png;input:click~570~495+move~620~28=$out/$lang/tasks-$name.png;$(shot home home-bar)"
      elif [[ $phase = before ]]; then
        $here/capture.sh $profile $lang $palette "$(shot home home)"
      elif [[ $phase = narrow* ]]; then
        # The app's narrowest window at 125%, for phones: 1440x1756.
        if [[ $phase = narrow ]]; then page="reader:$note" name2=reader-narrow; else page=home name2=home-narrow; fi
        WINDOW=720x877 COURSE2MD_CAPTURE_SCALE=1.25 $here/capture.sh $profile $lang $palette "$page=$raw/first.png;input:move~6~300=$out/$lang/$name2-$name.png"
      else
        $here/capture.sh $profile $lang $palette "$(shot library library)$(shot "reader:$note" reader)$(shot "reader:$note~shots" screenshots)$(shot "reader:$note~shot:5" viewer)$(shot settings:appearance settings)"
      fi
    done
  done
done
