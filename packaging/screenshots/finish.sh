#!/bin/zsh
# finish.sh RAW OUT : README and website versions of the pictures shots.sh made.
#   OUT/docs/{en,zh}/NAME-{light,dark}.png             1600x1095, 256 colours, as docs/images
#   OUT/site/{en,zh}/NAME-{light,dark}-{480,960,1600}.avif and -960.jpg, as site/images/app
#   OUT/site/{en,zh}/{home,reader}-narrow-{light,dark}-{720,1080}.avif, for phones
set -e
raw=${1:A}; out=${2:A}; work=$(mktemp -d)
for lang in en zh; do
  mkdir -p $out/{docs,site}/$lang
  for name in home library reader screenshots settings tasks viewer; do
    for theme in light dark; do
      from=$raw/$lang/$name-$theme.png; to=$out/site/$lang/$name-$theme
      # Only a change of size: 2280x1560 as drawn, 1600x1095 as shown.
      # The website's AVIFs are 1096 high, an even number, for their halved colour planes.
      for size in 1600x1095 1600x1096 960x658 480x328; do magick $from -alpha off -filter Lanczos -resize $size! -strip PNG24:$work/$size.png; done
      pngquant --quality 85-100 --speed 1 --force --output $out/docs/$lang/$name-$theme.png 256 $work/1600x1095.png
      oxipng -q -o 4 --strip all $out/docs/$lang/$name-$theme.png
      for size in 1600x1096 960x658 480x328; do avifenc -r limited -q ${AVIF_Q:-60} -s 2 -y 420 -j all --cicp 1/13/6 --ignore-icc $work/$size.png $to-${size%x*}.avif >/dev/null; done
      magick $work/960x658.png -sampling-factor 4:2:0 -quality 86 $to-960.jpg
    done
  done
  for name in home reader; do
    for theme in light dark; do
      for size in 720x878 1080x1318; do
        magick $raw/$lang/$name-narrow-$theme.png -alpha off -filter Lanczos -resize $size! -strip PNG24:$work/$size.png
        avifenc -r limited -q ${AVIF_Q:-60} -s 2 -y 420 -j all --cicp 1/13/6 --ignore-icc $work/$size.png $out/site/$lang/$name-narrow-$theme-${size%x*}.avif >/dev/null
      done
    done
  done
done
trash $work
