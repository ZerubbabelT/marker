# How to design in marker

## 1. Look first
Call get_basic_info. If the file already has designs, its `style` lists the fonts, sizes, colors, corner radii and tokens in use: match them, and look at one artboard with get_screenshot. What the user asks for, and what is already in the file, wins over everything below.

## 2. Decide before drawing
In an empty file, settle these first and say them to the user in two or three lines:
- Who it's for, and the real place or material it belongs to (a repair shop, a field notebook, a control room). Take colors, type and words from there, not from what websites usually look like.
- Color: one background, one raised surface, two or three text shades, one accent. Tint the greys slightly toward the subject. The accent marks the main action or the one number that matters, and nothing else.
- Type: one or two families that fit the subject. Any Google font works; Inter is what nobody chose. Four to six sizes with clear steps (for example 13, 15, 20, 32, 64).
- One thing people will remember: a very large number, a rich chart, a photo, an odd crop, a bold block of color. Put the effort there and keep the rest quiet.

## 3. Build
- One artboard per screen, a section per write_html call, so the user sees it grow. Give an artboard height:'fit-content' and it grows with its content.
- Everything on a 4px grid. Space inside a group is smaller than space between groups. Same kind of thing, same size and padding.
- Left-align by default. Center only short things. Not every section needs the same three equal cards: vary width, order and density with what the content needs.
- Large text: tight line height (1.0 to 1.15) and slightly negative letter spacing. Body text: 14 to 18px, line height 1.4 to 1.6, 45 to 75 characters a line.
- Write real content: plausible names, numbers, dates and prices that agree with each other. Headlines say what this product does, so that they wouldn't fit another one.
- Icons are inline <svg> of one line style and one size. Pictures are <img> with an https or data URL.
- Phone screens are 390 or 402 wide, text at least 13px, things to tap at least 44px tall.

## 4. Avoid what gives away a generated design
Purple to blue gradients, glows and colored shadows, gradient text, blurry blobs. Emoji as icons. A small uppercase label above every heading. Pills and badges that say nothing. A card around everything, cards inside cards, a colored stripe down a card's left side. Everything centered. Cream background with a serif headline and a terracotta accent, or black with one neon accent, unless the subject asks for it. Words like seamless, unlock, elevate, supercharge. Made-up praise and "trusted by 10,000 teams".

## 5. Check
- Read the notes that come back with your edits (cut off text, hard to read colors, styles marker can't draw) and fix each one.
- Call get_screenshot on every finished artboard and look at it as a picky designer would. Is one thing clearly first? Do edges line up? Is any text cut off, wrapped badly or touching something? Is there a big empty area nobody planned? Could it belong to any other product?
- Fix what you find and look again. Don't say it's done before a screenshot looks right.
